use super::*;
use anyhow::{Context as _, Result, ensure};
use devkit::api::{
    self, BodyKind, ContainerKind, Field as ApiField, SavedApi,
    assertions::{Assertion, Operator, Target, Verdict},
    exchange::{CollectionFormat, ImportReport},
    preview::PreviewKind,
    transport::{Session, Step},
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
mod history;
mod saved_output;
mod tree;
use batch::{BatchBody, BatchBodyBuffer, BatchResponse};
use history::{HistoryDetail, HistoryList, HistoryMutation, HistoryWrites};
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
    Search,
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
fn request_address(request: &api::Request) -> String {
    let query = api::query_string(&request.query);
    if query.is_empty() {
        request.url.clone()
    } else {
        format!("{}?{}", request.url, query)
    }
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
    fn new(view: &str, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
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
        cx: &mut Context<Workbench>,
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

pub(super) struct ApiState {
    pub(super) saved: SavedApi,
    edited: Option<api::Request>,
    destination: Option<RequestDestination>,
    editor: Option<RequestEditor>,
    header_suggestions: Option<HeaderSuggestions>,
    environment: Option<EnvironmentEditor>,
    resource: Option<ResourceEditor>,
    page: Page,
    history_open: bool,
    pub(super) history_writes: HistoryWrites,
    file_saves: usize,
    history_list: HistoryList,
    history_load: Option<Task<()>>,
    selected_history: Option<String>,
    history_detail: Option<HistoryDetail>,
    action: Option<(ResourceAction, String)>,
    action_output: Entity<EditorState>,
    dialog_focus: FocusHandle,
    section: &'static str,
    response_display: ResponseDisplay,
    selected_container: Option<String>,
    collapsed: Vec<String>,
    search_collapsed: Vec<String>,
    request_tree: RefCell<Option<RequestTree>>,
    tree_scroll: UniformListScrollHandle,
    reveal_request: Cell<bool>,
    search: Entity<InputState>,
    import_url: Entity<InputState>,
    import: Option<ImportForm>,
    export: Option<ExportForm>,
    transfer_error: Option<String>,
    setting_methods: Entity<InputState>,
    setting_timeout: Entity<InputState>,
    setting_response_view: Entity<SelectState<Vec<ResponseViewOption>>>,
    pub(super) responses: BTreeMap<String, api::Response>,
    batch_responses: BTreeMap<String, BatchResponse>,
    batch_body_buffer: BatchBodyBuffer,
    loaded_batch_response: Option<String>,
    batch_response_load: Option<(String, Task<()>)>,
    verdicts: BTreeMap<String, Vec<Verdict>>,
    assertion_checks: BTreeMap<String, AssertionCheck>,
    pub(super) request_save: bool,
    saved_output_load: Option<(String, Task<()>)>,
    handled_saved_outputs: std::collections::BTreeSet<String>,
    deferred_assertions: std::collections::BTreeSet<String>,
    request_errors: BTreeMap<String, String>,
    steps: Vec<Step>,
    batch_run: bool,
    batch_plan: Option<BatchPlan>,
    batch_names: Vec<String>,
    batch_end: BatchEnd,
    session: Arc<Session>,
    pub(super) busy: bool,
    cancel: Arc<AtomicBool>,
    generation: u64,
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
                this.api_changed(change.clone(), window, cx);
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
                this.api_changed(change.clone(), window, cx);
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
            this.api_changed(change.clone(), window, cx)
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
                            this.api_show_header_suggestions(id);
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
impl RequestEditor {
    fn new(
        request: &api::Request,
        methods: &[String],
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let mut subscriptions = Vec::new();
        let change = Change::Request(request.id.clone(), false);
        let mut methods = methods.to_vec();
        if !methods.contains(&request.method) {
            methods.push(request.method.clone());
        }
        let selected = methods
            .iter()
            .position(|s| s == &request.method)
            .unwrap_or(0);
        let body_kind = choice(
            BodyKind::ALL.iter().map(|k| tr(k.label()).into()).collect(),
            BodyKind::ALL
                .iter()
                .position(|&k| k == request.body.kind)
                .unwrap_or(0),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        Self {
            id: request.id.clone(),
            name: input(
                request.name.clone(),
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            url: input(
                request_address(request),
                Change::Request(request.id.clone(), true),
                &mut subscriptions,
                window,
                cx,
            ),
            method: choice(
                methods.iter().map(|s| s.clone().into()).collect(),
                selected,
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            body_kind,
            body: editor(
                request.body.text.clone(),
                body_language(request.body.kind),
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw_headers: editor(
                request
                    .raw_headers
                    .clone()
                    .unwrap_or_else(|| raw_header_text(&request.headers)),
                "text",
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw: request.raw_headers.is_some(),
            path_values: request
                .path_params
                .iter()
                .map(|field| {
                    let value = input(
                        field.value.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    );
                    value.update(cx, |state, cx| {
                        state.set_placeholder(tr("填写路径参数"), window, cx);
                        state.set_masked(field.sensitive(), window, cx);
                    });
                    value
                })
                .collect(),
            query: request
                .query
                .iter()
                .map(|f| {
                    row(
                        "query",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            headers: request
                .headers
                .iter()
                .map(|f| {
                    row(
                        "headers",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            form: request
                .body
                .fields
                .iter()
                .map(|f| {
                    row(
                        "form",
                        f.clone(),
                        change.clone(),
                        &mut subscriptions,
                        window,
                        cx,
                    )
                })
                .collect(),
            assertions: request
                .assertions
                .iter()
                .map(|a| assertion(a.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            _subscriptions: subscriptions,
        }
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
            responses: saved
                .request_outputs
                .iter()
                .filter_map(|(id, output)| {
                    output
                        .response
                        .clone()
                        .map(|response| (id.clone(), response))
                })
                .collect(),
            verdicts: saved
                .request_outputs
                .iter()
                .map(|(id, output)| (id.clone(), output.verdicts.clone()))
                .collect(),
            assertion_checks: BTreeMap::new(),
            request_save: false,
            saved_output_load: None,
            handled_saved_outputs: Default::default(),
            deferred_assertions: Default::default(),
            request_errors: saved
                .request_outputs
                .iter()
                .filter_map(|(id, output)| output.error.clone().map(|error| (id.clone(), error)))
                .collect(),
            batch_responses: BTreeMap::new(),
            batch_body_buffer: BatchBodyBuffer::default(),
            loaded_batch_response: None,
            batch_response_load: None,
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
            history_open: false,
            history_writes: HistoryWrites::default(),
            file_saves: 0,
            history_list: HistoryList::default(),
            history_load: None,
            selected_history: None,
            history_detail: None,
            action: None,
            action_output: cx.new(|cx| EditorState::new(window, cx).language("text")),
            dialog_focus: cx.focus_handle(),
            section: "Body",
            selected_container: None,
            collapsed: vec![],
            search_collapsed: vec![],
            request_tree: RefCell::default(),
            tree_scroll: UniformListScrollHandle::new(),
            reveal_request: Cell::new(false),
            search: {
                let search = input("", Change::Search, &mut subscriptions, window, cx);
                search.update(cx, |state, cx| {
                    state.set_placeholder(tr("搜索请求名称或 URL"), window, cx)
                });
                search
            },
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
            steps: vec![],
            batch_run: false,
            batch_plan: None,
            batch_names: Vec::new(),
            batch_end: BatchEnd::default(),
            session: Arc::new(Session::default()),
            busy: false,
            cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            message: String::new(),
            error: false,
            _subscriptions: subscriptions,
        }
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
        self.request_tree.get_mut().take();
        self.cancel();
        if let Some(edited) = self.edited.as_mut().filter(|request| request.id == id) {
            edited.parent = Some(destination);
        }
        Ok(())
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(detail) = &self.history_detail {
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
        if edited == saved {
            return false;
        }
        let comparable = |mut request: api::Request| {
            for field in request
                .query
                .iter_mut()
                .chain(&mut request.headers)
                .chain(&mut request.body.fields)
            {
                field.secret = field.sensitive();
            }
            request
        };
        comparable(edited.clone()) != comparable(saved.clone())
    }
    fn request_parent(&self) -> Option<String> {
        self.selected_container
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
        self.busy
            || !self.assertion_checks.is_empty()
            || self.request_save
            || self.saved_output_load.is_some()
            || self.history_writes.active
            || self.file_saves != 0
            || self.history_list.loading()
            || self.history_load.is_some()
            || self.batch_response_load.is_some()
            || self
                .import
                .as_ref()
                .is_some_and(|form| form.worker.is_some())
    }
    pub(super) fn request_saving(&mut self, cx: &mut Context<Workbench>) -> bool {
        if self.request_save {
            self.message = tr("正在保存请求…").into();
            self.error = false;
            cx.notify();
        }
        self.request_save
    }
    pub(super) fn draft_captured_by(&self, saved: &SavedApi) -> bool {
        !self.request_changed()
            || self
                .edited
                .as_ref()
                .is_some_and(|edited| saved.requests.iter().any(|request| request == edited))
    }
    fn history_entry(&self) -> Option<&api::History> {
        self.history_detail.as_ref().map(|detail| &detail.entry)
    }
    fn displayed_response(&self) -> &ResponseDisplay {
        self.history_detail
            .as_ref()
            .map_or(&self.response_display, |detail| &detail.response)
    }
    fn displayed_response_mut(&mut self) -> &mut ResponseDisplay {
        self.history_detail
            .as_mut()
            .map_or(&mut self.response_display, |detail| &mut detail.response)
    }
    fn pretty_response_text(&self, id: &str, response: &api::Response, cx: &App) -> Option<String> {
        if self.saved.active_request.as_deref() == Some(id) {
            self.response_display
                .pretty_text(response, self.batch_run, cx)
        } else {
            None
        }
    }
    fn cancel(&mut self) {
        if self.busy && self.batch_run {
            self.batch_end = BatchEnd::Cancelled;
        }
        self.cancel.store(true, Ordering::Relaxed);
        self.generation += 1;
        self.busy = false;
    }
}
impl Drop for ApiState {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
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

impl Workbench {
    pub(super) fn refresh_api_localization(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api.search.update(cx, |state, cx| {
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

    fn api_show_header_suggestions(&mut self, input: EntityId) {
        self.api.header_suggestions = Some(HeaderSuggestions {
            input,
            selected: None,
            scroll: ScrollHandle::new(),
        });
    }

    fn api_choose_header_suggestion(
        &mut self,
        input: &Entity<InputState>,
        value: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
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

    fn save_api_settings(
        &mut self,
        settings: api::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let follow_changed = settings.follow_redirects != self.api.saved.settings.follow_redirects;
        let mut saved = self.api.snapshot();
        saved.settings = settings;
        let snapshot = self.workspace_snapshot(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let result = result.context("保存 API 设置失败");
                if result.is_ok() {
                    this.apply_api_settings(window, cx);
                } else {
                    let previous =
                        ResponseViewOption::index(&this.api.saved.settings.response_view);
                    this.api.setting_response_view.update(cx, |state, cx| {
                        state.set_selected_index(previous, window, cx)
                    });
                }
                if follow_changed {
                    if result.is_ok() && !this.api.busy {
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

    fn apply_api_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = std::mem::replace(
            &mut self.api.saved.settings,
            self.workspace.api.settings.clone(),
        );
        let settings = &self.api.saved.settings;
        if settings.methods != previous.methods
            && let Some(editor) = &self.api.editor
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
            self.api.response_display.view = settings.response_view.clone();
            self.api_refresh_output(window, cx);
        }
    }

    fn api_settings_result(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        self.settings_feedback = Some(match result {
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

    pub(super) fn api_close_overlay(&mut self) {
        if self.api.request_save {
            return;
        }
        self.api.batch_plan = None;
        if self.workspace.module == Module::Http {
            if self.api_modal_open() {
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
    pub(super) fn api_modal_open(&self) -> bool {
        self.workspace.module == Module::Http
            && (self.api.resource.is_some()
                || self.api.action.is_some()
                || self.api.page != Page::Requests)
    }
    fn api_open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.request_saving(cx) {
            return;
        }
        self.api.history_load = None;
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
    fn api_changed(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        match change {
            Change::Request(id, url_changed) => {
                if self.api.editor.as_ref().is_none_or(|e| e.id != id) {
                    return;
                }
                let previous = self.api.request().map(|r| r.assertions.clone());
                let result = self.api_sync_request(url_changed, window, cx);
                self.api.result(result);
                if self.api.busy {
                    self.api.cancel();
                    self.api.message = "编辑已取消正在执行的请求，结果不会覆盖当前内容".into();
                } else {
                    self.api.generation += 1;
                }
                if previous.as_ref() != self.api.request().map(|r| &r.assertions) {
                    self.api_revalidate(cx);
                }
            }
            Change::Environment => {
                self.api.message.clear();
                self.api.error = false;
                if let Some(e) = &mut self.api.environment {
                    for row in &mut e.rows {
                        if row.read(cx).sensitive() {
                            row.value.secret = true;
                        }
                        let secret = row.read(cx).sensitive();
                        row.input
                            .update(cx, |s, cx| s.set_masked(secret, window, cx));
                    }
                }
            }
            Change::ImportUrl => self.api.transfer_error = None,
            Change::Search => {
                self.api.search_collapsed.clear();
                if self.api.history_open {
                    self.api_search_history(window, cx);
                }
            }
            Change::General => (),
        }
        cx.notify();
    }
    fn api_sync_request(
        &mut self,
        url_changed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if let Some(e) = &mut self.api.editor {
            for row in e.headers.iter_mut().chain(&mut e.query).chain(&mut e.form) {
                if row.read(cx).sensitive() {
                    row.value.secret = true;
                }
            }
        }
        let Some(e) = &mut self.api.editor else {
            return Ok(());
        };
        let r = if let Some(saved) = self.api.saved.requests.iter().find(|r| r.id == e.id) {
            self.api.edited.get_or_insert_with(|| saved.clone())
        } else {
            return Ok(());
        };
        r.name = e.name.read(cx).value().into();
        r.method = e
            .method
            .read(cx)
            .selected_value()
            .map(|s| s.to_string())
            .unwrap_or_else(|| "GET".into());
        if url_changed {
            let previous: Vec<_> = e.query.iter().map(|f| f.read(cx)).collect();
            r.query.clear();
            r.set_url(e.url.read(cx).value().as_ref());
            if api::query_string(&previous) == api::query_string(&r.query) {
                r.query = previous;
            } else {
                for field in &mut r.query {
                    field.secret = previous
                        .iter()
                        .any(|old| old.secret && old.name == field.name);
                }
                let change = Change::Request(e.id.clone(), false);
                e.query = r
                    .query
                    .iter()
                    .map(|f| {
                        row(
                            "query",
                            f.clone(),
                            change.clone(),
                            &mut e._subscriptions,
                            window,
                            cx,
                        )
                    })
                    .collect();
            }
        } else {
            r.query = e.query.iter().map(|f| f.read(cx)).collect();
            let query = api::query_string(&r.query);
            let url = if query.is_empty() {
                r.url.clone()
            } else {
                format!("{}?{query}", r.url)
            };
            if e.url.read(cx).value().as_ref() != url {
                e.url.update(cx, |s, cx| s.set_value(url, window, cx));
            }
        }
        for (field, input) in r.path_params.iter_mut().zip(&e.path_values) {
            field.value = input.read(cx).value().into();
        }
        let headers = if e.raw {
            let source = e.raw_headers.read(cx).value().to_string();
            r.raw_headers = Some(source.clone());
            updated_raw_headers(&source, &r.headers)
        } else {
            r.raw_headers = None;
            Ok(e.headers.iter().map(|f| f.read(cx)).collect())
        };
        r.body.kind = BodyKind::ALL[e
            .body_kind
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)];
        let language = match r.body.kind {
            BodyKind::Json => "json",
            BodyKind::Xml => "xml",
            BodyKind::Html => "html",
            _ => "text",
        };
        if e.body.read(cx).language_name().as_ref() != language {
            e.body.update(cx, |s, cx| s.set_highlighter(language, cx));
        }
        r.body.text = e.body.read(cx).value().into();
        r.body.fields = e.form.iter().map(|f| f.read(cx)).collect();
        r.assertions = e.assertions.iter().map(|a| a.read(cx)).collect();
        for row in e.query.iter().chain(&e.form) {
            let secret = row.read(cx).sensitive();
            row.input
                .update(cx, |s, cx| s.set_masked(secret, window, cx));
        }
        r.headers = headers?;
        Ok(())
    }
    fn api_revalidate(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.api.request() else {
            return;
        };
        let id = request.id.clone();
        let assertions = request.assertions.clone();
        self.api.assertion_checks.remove(&id);
        let Some(response) = self.api.responses.get(&id).cloned() else {
            if self.api.needs_saved_output(&id) || self.api.batch_responses.contains_key(&id) {
                self.api.deferred_assertions.insert(id);
            }
            return;
        };
        let variables = self.api.saved.environment_variables().to_vec();
        let target = id.clone();
        let active = Arc::new(AtomicBool::new(true));
        let current = active.clone();
        let task = cx.spawn(async move |view, cx| {
            let evaluation = current.clone();
            let verdicts = cx
                .background_spawn(async move {
                    api::assertions::evaluate_all_while(&assertions, &response, &variables, || {
                        evaluation.load(Ordering::Relaxed)
                    })
                })
                .await;
            if let Some(verdicts) = verdicts {
                let _ = view.update(cx, |this, cx| {
                    if current.load(Ordering::Relaxed) {
                        this.api.assertion_checks.remove(&target);
                        this.api.verdicts.insert(target, verdicts);
                        cx.notify();
                    }
                });
            }
        });
        self.api.assertion_checks.insert(
            id,
            AssertionCheck {
                active,
                _task: task,
            },
        );
    }
    fn api_assertion_environment_changed(&mut self, previous: &[ApiField], cx: &mut Context<Self>) {
        let variables = self.api.saved.environment_variables();
        if previous != variables
            && self.api.request().is_some_and(|request| {
                request
                    .assertions
                    .iter()
                    .filter(|rule| rule.enabled && rule.expected.contains("${"))
                    .any(|rule| {
                        let expand = |fields| {
                            api::expand_variables(&rule.expected, fields).map_err(|e| e.to_string())
                        };
                        expand(previous) != expand(variables)
                    })
            })
        {
            self.api_revalidate(cx);
        }
    }
    fn api_open_request(
        &mut self,
        id: &str,
        history: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.request_saving(cx) {
            return;
        }
        self.api.history_load = None;
        if self.api.request_by_id(id).is_none() {
            if history.is_some() {
                self.api.message =
                    tr("请求库中找不到原请求，可从历史记录菜单选择“恢复为新请求”。").into();
                self.api.error = true;
                cx.notify();
            }
            return;
        }
        if history.is_some() && self.api.saved.active_request.as_deref() == Some(id) {
            self.api.history_detail = None;
            self.api.selected_history = history.map(str::to_owned);
            self.api.message.clear();
            self.api.error = false;
            cx.notify();
            return;
        }
        let destination = RequestDestination::Open(id.into(), history.map(str::to_owned));
        if self.api.saved.active_request.as_deref() != Some(id) && self.api.request_changed() {
            self.api_prompt_navigation(destination, window, cx);
        } else {
            self.api_complete_navigation(destination, window, cx);
        }
    }
    fn api_show_request(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.api.history_load = None;
        if self.api.saved.active_request.as_deref() != Some(id) {
            self.api.edited = None;
        }
        if let Some(r) = self.api.request_by_id(id).cloned() {
            self.api.selected_container = r.parent.clone();
            self.api.editor = Some(RequestEditor::new(
                &r,
                &self.api.saved.settings.methods,
                window,
                cx,
            ));
            self.api.saved.active_request = Some(id.into());
            if !self.api.saved.open_tabs.iter().any(|s| s == id) {
                self.api.saved.open_tabs.push(id.into());
            }
            self.api.resource = None;
            self.api.action = None;
            self.api.destination = None;
            self.api.selected_history = None;
            self.api.history_detail = None;
            self.api.page = Page::Requests;
            self.api_refresh_output(window, cx);
            self.api.focus(window, cx);
            cx.notify();
        }
    }
    fn api_new_request(
        &mut self,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(parent) = parent.or_else(|| self.api.request_parent()) else {
            self.api.message = "请先新建项目，再从项目菜单中新建请求".into();
            self.api.error = false;
            self.api_resource_form(
                ResourceOperation::Create(ContainerKind::Project),
                window,
                cx,
            );
            return;
        };
        let r = api::Request {
            parent: Some(parent),
            ..api::Request::default()
        };
        self.api_create_request(r, None, window, cx);
    }
    fn api_create_request(
        &mut self,
        request: api::Request,
        history: Option<RestoredHistory>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.request_saving(cx) {
            return;
        }
        let destination = RequestDestination::Create(Box::new(request), history);
        if self.api.request_changed() {
            self.api_prompt_navigation(destination, window, cx);
        } else {
            self.api_complete_navigation(destination, window, cx);
        }
    }
    fn api_defer_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.api.request_saving(cx) {
            return true;
        }
        if !self.api.request_changed() {
            return false;
        }
        self.api_prompt_navigation(destination, window, cx);
        true
    }
    fn api_prompt_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.api.edited.as_ref().unwrap().id.clone();
        self.api_resource_action(ResourceAction::LeaveRequest, id, window, cx);
        self.api.destination = Some(destination);
    }
    fn api_complete_navigation(
        &mut self,
        destination: RequestDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match destination {
            RequestDestination::Open(id, history) => {
                self.api_show_request(&id, window, cx);
                self.api.selected_history = history;
                self.persist(cx);
            }
            RequestDestination::Create(mut request, history) => {
                let id = request.id.clone();
                if request.name.trim().is_empty() {
                    request.name = api::Request::default().name;
                }
                let mut saved = self.api.snapshot();
                saved.requests.push(*request);
                saved.open_tabs.push(id.clone());
                saved.active_request = Some(id.clone());
                if let Some(history) = &history {
                    saved
                        .request_outputs
                        .insert(id.clone(), history.output.clone());
                }
                self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
                    if let Err(error) = result.context("新建请求失败") {
                        this.api.result(Err(error));
                        return;
                    }
                    this.api.edited = None;
                    this.api.message.clear();
                    this.api.error = false;
                    if let Some(history) = history {
                        this.api_load_request_output(&id);
                        this.api_show_request(&id, window, cx);
                        this.api.selected_history = Some(history.id);
                    } else {
                        this.api_reveal_request(&id, window, cx);
                    }
                });
            }
            RequestDestination::Module(module) => self.select_module(module, window, cx),
            RequestDestination::Exit => self.request_close(window, cx),
        }
    }
    fn api_reveal_request(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self
            .api
            .saved
            .requests
            .iter()
            .find(|r| r.id == id)
            .and_then(|r| r.parent.as_deref());
        let project = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| Some(c.id.as_str()) == parent)
            .and_then(|c| c.parent.as_deref());
        self.api.collapsed.retain(|container| {
            let id = Some(container.as_str());
            id != parent && id != project
        });
        self.api.history_open = false;
        self.cancel_api_history_loads();
        if !self.api.search.read(cx).value().is_empty() {
            self.api
                .search
                .update(cx, |state, cx| state.set_value("", window, cx));
        }
        self.api.reveal_request.set(true);
        self.api_show_request(id, window, cx);
    }
    pub(super) fn guard_api_module_change(
        &mut self,
        module: Module,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.workspace.module != Module::Http || module == Module::Http {
            return true;
        }
        if self.api.import.is_some() || self.api.export.is_some() {
            self.api_close_overlay();
        }
        !self.api_defer_navigation(RequestDestination::Module(module), window, cx)
    }
    fn api_finish_navigation(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.request_saving(cx) {
            return;
        }
        let Some(id) = self.api.edited.as_ref().map(|request| request.id.clone()) else {
            return;
        };
        if save {
            self.api_start_request_save(AfterRequestSave::Continue, window, cx);
            return;
        }
        let Some(destination) = self.api.destination.take() else {
            return;
        };
        self.api_close_overlay();
        let changed_assertions = self.api.edited.as_ref().is_some_and(|edited| {
            self.api
                .saved
                .requests
                .iter()
                .find(|r| r.id == id)
                .is_some_and(|saved| saved.assertions != edited.assertions)
        });
        self.api.edited = None;
        if changed_assertions {
            self.api_revalidate(cx);
        }
        if matches!(
            destination,
            RequestDestination::Create(..)
                | RequestDestination::Module(_)
                | RequestDestination::Exit
        ) {
            self.api_show_request(&id, window, cx);
        }
        self.api_complete_navigation(destination, window, cx);
    }
    fn api_reconcile_requests(
        &mut self,
        active: Option<String>,
        tabs: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let exists = |id: &str| self.api.saved.requests.iter().any(|r| r.id == id);
        self.api.responses.retain(|id, _| exists(id));
        self.api.batch_responses.retain(|id, _| exists(id));
        self.api.verdicts.retain(|id, _| exists(id));
        self.api.assertion_checks.retain(|id, _| exists(id));
        self.api.request_errors.retain(|id, _| exists(id));
        self.api.handled_saved_outputs.retain(|id| exists(id));
        self.api.deferred_assertions.retain(|id| exists(id));
        self.api.saved.open_tabs = tabs.into_iter().filter(|id| exists(id)).collect();
        if active.as_deref().is_some_and(exists) {
            self.api.saved.active_request = active;
        } else {
            self.api.edited = None;
            self.api.editor = None;
            self.api.selected_history = None;
            self.api.history_detail = None;
            self.api.saved.active_request = None;
            if let Some(id) = self.api.saved.open_tabs.last().cloned() {
                self.api_show_request(&id, window, cx);
            }
        }
        self.api.clear_inactive_batch_response();
    }
    fn api_request_to_save(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<api::Request> {
        if self.api.saved.active_request.as_deref() == Some(id) {
            let previous = self.api.request().map(|request| request.assertions.clone());
            self.api_sync_request(false, window, cx)?;
            if previous.as_ref() != self.api.request().map(|request| &request.assertions) {
                self.api_revalidate(cx);
            }
        }
        let request = self.api.request_by_id(id).context("没有待保存的请求")?;
        if let Some(headers) = &request.raw_headers {
            parse_raw_headers(headers)?;
        }
        Ok(request.clone())
    }
    fn api_save_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api_start_request_save(AfterRequestSave::Stay, window, cx);
    }
    fn api_start_request_save(
        &mut self,
        after: AfterRequestSave,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.request_saving(cx) {
            return;
        }
        let result = (|| -> Result<()> {
            let id = self
                .api
                .editor
                .as_ref()
                .context("没有待保存的请求")?
                .id
                .clone();
            let request = self.api_request_to_save(&id, window, cx)?;
            ensure!(!request.name.trim().is_empty(), "请求名称不能为空");
            let mut saved = self.api.snapshot();
            *saved
                .requests
                .iter_mut()
                .find(|r| r.id == id)
                .context("请求不存在")? = request;
            self.api_commit_request_snapshot(saved, &id, &id, after, window, cx)
        })();
        self.api.result(result);
        cx.notify();
    }
    fn api_save_request_as(
        &mut self,
        source: &str,
        name: String,
        parent: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut request = self.api_request_to_save(source, window, cx)?;
        let target = api::id();
        request.id = target.clone();
        request.name = name;
        request.parent = parent;
        let mut saved = self.api.snapshot();
        saved.requests.push(request);
        saved.open_tabs.push(target.clone());
        saved.active_request = Some(target.clone());
        self.api_commit_request_snapshot(
            saved,
            source,
            &target,
            AfterRequestSave::OpenCopy,
            window,
            cx,
        )
    }
    fn api_load_request_output(&mut self, target: &str) {
        if let Some(output) = self.api.saved.request_outputs.get(target).cloned() {
            self.api.apply_saved_output(target, &output);
        }
    }
    fn api_commit_request_snapshot(
        &mut self,
        saved: SavedApi,
        source: &str,
        target: &str,
        after: AfterRequestSave,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(!self.workspace_busy(), "工作区正在保存，请稍后再试");
        let batch = self.api.batch_responses.get(source).cloned();
        let deferred = self
            .api
            .needs_saved_output(source)
            .then(|| (self.store.prepare_request_output(), source.to_owned()));
        let mut output = api::RequestOutput {
            response: self.api.responses.get(source).cloned(),
            verdicts: self.api.verdicts.get(source).cloned().unwrap_or_default(),
            error: self.api.request_errors.get(source).cloned(),
        };
        let rules = (self.api.assertion_checks.contains_key(source)
            || self.api.deferred_assertions.contains(source))
        .then(|| self.api.request_by_id(source))
        .flatten()
        .map(|request| {
            (
                request.assertions.clone(),
                self.api.saved.environment_variables().to_vec(),
            )
        });
        let draft = self
            .api
            .edited
            .as_ref()
            .filter(|request| request.id == source)
            .cloned();
        let target = target.to_owned();
        let saved_id = target.clone();
        let mut snapshot = self.workspace_snapshot(saved);
        self.supersede_draft_save();
        let save = self.store.prepare_save();
        self.api.request_save = true;
        self.api.message = tr("正在保存请求…").into();
        self.api.error = false;
        cx.spawn_in(window, async move |view, cx| {
            let (snapshot, result) = cx
                .background_spawn(async move {
                    let result = (|| -> Result<()> {
                        if let Some((load, id)) = deferred {
                            output = load(&id)?;
                        }
                        if output.response.is_none() {
                            output.response =
                                batch.as_ref().map(BatchResponse::load).transpose()?;
                        }
                        if let Some(((assertions, variables), response)) =
                            rules.zip(output.response.as_ref())
                        {
                            output.verdicts =
                                api::assertions::evaluate_all(&assertions, response, &variables);
                        }
                        snapshot.api.deferred_outputs.remove(&saved_id);
                        if output != api::RequestOutput::default() {
                            snapshot
                                .api
                                .request_outputs
                                .insert(saved_id, Arc::new(output));
                        } else {
                            snapshot.api.request_outputs.remove(&saved_id);
                        }
                        save(&snapshot)
                    })()
                    .context("保存请求失败");
                    (snapshot, result)
                })
                .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.api.request_save = false;
                if let Err(error) = result {
                    if error.is::<devkit::workspace::SaveConflict>() {
                        this.record_workspace_conflict(snapshot);
                    }
                    this.api.result(Err(error));
                    if this.draft_pending {
                        this.persist(cx);
                    }
                    cx.notify();
                    return;
                }
                this.workspace.database = snapshot.database;
                this.workspace.api = snapshot.api;
                this.api
                    .saved
                    .requests
                    .clone_from(&this.workspace.api.requests);
                this.api
                    .saved
                    .request_outputs
                    .clone_from(&this.workspace.api.request_outputs);
                this.api
                    .saved
                    .deferred_outputs
                    .clone_from(&this.workspace.api.deferred_outputs);
                this.api.request_tree.get_mut().take();
                let unchanged = this.api.edited.as_ref() == draft.as_ref();
                this.api.message = if unchanged {
                    tr("请求已保存")
                } else {
                    tr("请求已保存，仍有新的未保存修改")
                }
                .into();
                this.api.error = false;
                if unchanged {
                    this.api.edited = None;
                    match after {
                        AfterRequestSave::Stay => (),
                        AfterRequestSave::Continue => {
                            if let Some(destination) = this.api.destination.take() {
                                this.api_close_overlay();
                                this.api_complete_navigation(destination, window, cx);
                                cx.notify();
                                return;
                            }
                        }
                        AfterRequestSave::OpenCopy => {
                            this.api_load_request_output(&target);
                            this.api_reveal_request(&target, window, cx);
                        }
                    }
                }
                this.persist(cx);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    fn api_write_requests(
        &mut self,
        saved: SavedApi,
        window: &mut Window,
        cx: &mut Context<Self>,
        finish: impl FnOnce(&mut Self, Result<()>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if let Err(error) = saved.validate() {
            finish(self, Err(error), window, cx);
            cx.notify();
            return;
        }
        let snapshot = self.workspace_snapshot(saved);
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                if result.is_ok() {
                    this.api.saved = this.workspace.api.clone();
                    this.api.request_tree.get_mut().take();
                }
                finish(this, result, window, cx);
            },
        );
    }
    pub(super) fn guard_api_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.api.request_changed() {
            self.workspace.module = Module::Http;
            self.api_prompt_navigation(RequestDestination::Exit, window, cx);
            return false;
        }
        true
    }
    fn api_select_response_view(
        &mut self,
        view: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.api.displayed_response_mut().view = view.into();
        if self.api.history_detail.is_some() {
            let response = self.api.history_entry().map(|entry| entry.output.clone());
            let result = self.api.displayed_response_mut().refresh(
                response
                    .as_deref()
                    .and_then(|output| output.response.as_ref()),
                false,
                self.preview_directory.path(),
                window,
                cx,
            );
            self.api.result(result);
        } else {
            self.api_refresh_output(window, cx);
        }
        cx.notify();
    }
    fn api_copy_response_body(&mut self, cx: &mut Context<Self>) {
        let response = if self.api.history_detail.is_some() {
            self.api
                .history_entry()
                .and_then(|entry| entry.output.response.as_ref())
        } else {
            self.api
                .saved
                .active_request
                .as_ref()
                .and_then(|id| self.api.responses.get(id))
        };
        if let Some(response) = response {
            let text = self
                .api
                .displayed_response()
                .pretty_text(
                    response,
                    self.api.history_detail.is_none() && self.api.batch_run,
                    cx,
                )
                .unwrap_or_else(|| response.text());
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.api.message = "已复制响应正文".into();
            self.api.error = false;
            cx.notify();
        }
    }
    pub(super) fn api_refresh_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api_load_active_saved_output(window, cx);
        self.api_load_active_batch_response(window, cx);
        let response = self
            .api
            .saved
            .active_request
            .as_ref()
            .and_then(|id| self.api.responses.get(id));
        let result = self.api.response_display.refresh(
            response,
            self.api.batch_run,
            self.preview_directory.path(),
            window,
            cx,
        );
        self.api.result(result);
    }
    pub(super) fn run_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.editor.is_none()
            || self.api.page != Page::Requests
            || self.api.history_detail.is_some()
            || self.api.resource.is_some()
            || self.api.action.is_some()
            || self.database.form_open()
        {
            return;
        }
        if let Err(error) = self.api_sync_request(false, window, cx) {
            self.api.result(Err(error));
            cx.notify();
            return;
        }
        let Some(r) = self.api.request().cloned() else {
            return;
        };
        self.api_run(vec![r], false, false, window, cx);
    }
    fn api_run(
        &mut self,
        requests: Vec<api::Request>,
        batch: bool,
        stop_on_failure: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.busy || requests.is_empty() {
            return;
        }
        for request in &requests {
            self.api.assertion_checks.remove(&request.id);
            if self
                .api
                .saved_output_load
                .as_ref()
                .is_some_and(|(id, _)| id == &request.id)
            {
                self.api.saved_output_load = None;
            }
            if self.api.saved.deferred_outputs.contains(&request.id) {
                self.api.handled_saved_outputs.insert(request.id.clone());
            }
            self.api.deferred_assertions.remove(&request.id);
            self.api.clear_response(&request.id);
            self.api.verdicts.remove(&request.id);
            self.api.request_errors.remove(&request.id);
        }
        self.api.cancel();
        self.api.batch_run = batch;
        self.api.batch_names = if batch {
            self.api.response_display.view = "results".into();
            requests
                .iter()
                .map(|request| request.name.clone())
                .collect()
        } else {
            Vec::new()
        };
        self.api.batch_end = BatchEnd::Running;
        self.api_refresh_output(window, cx);
        self.api.cancel = Arc::new(AtomicBool::new(false));
        self.api.busy = true;
        self.api.message = format!("正在执行 {} 个请求…", requests.len());
        self.api.error = false;
        self.api.steps.clear();
        let generation = self.api.generation;
        let cancel = self.api.cancel.clone();
        let api = self.api.saved.clone();
        let session = self.api.session.clone();
        let batch_body_buffer = self.api.batch_body_buffer.clone();
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        let spawned = std::thread::Builder::new()
            .name("devkit-api".into())
            .spawn(move || {
                let mut spool_error = None;
                api::transport::run_each_step(
                    &session,
                    &api,
                    requests,
                    stop_on_failure,
                    &cancel,
                    |mut step| {
                        let mut body = None;
                        if batch && let Some(response) = &mut step.response {
                            match BatchBody::spool(response, &batch_body_buffer) {
                                Ok(stored) => body = stored,
                                Err(error) => spool_error = Some(error),
                            }
                        }
                        sender.unbounded_send(ApiEvent::Step(step, body)).is_ok()
                            && spool_error.is_none()
                    },
                );
                let _ = sender.unbounded_send(ApiEvent::Done(spool_error));
            });
        if let Err(error) = spawned {
            self.api.busy = false;
            self.api.batch_run = false;
            self.api_refresh_output(window, cx);
            self.api.result(Err(error.into()));
            cx.notify();
            return;
        }
        cx.spawn_in(window, async move |view, cx| {
            let mut finished = false;
            let mut passed = 0;
            while let Some(event) = receiver.next().await {
                let done = matches!(event, ApiEvent::Done(_));
                finished |= done;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.api.generation != generation {
                        return;
                    }
                    match event {
                        ApiEvent::Step(step, body) => {
                            passed += usize::from(step.passed());
                            let entry = api::History {
                                id: api::id(),
                                timestamp: chrono::Local::now().to_rfc3339(),
                                request: step.request.clone(),
                                output: Arc::new(api::RequestOutput {
                                    response: step.response.clone(),
                                    verdicts: step.verdicts.clone(),
                                    error: step.error.clone(),
                                }),
                                status: step.response.as_ref().map(|r| r.status),
                                duration_ms: step
                                    .response
                                    .as_ref()
                                    .map(|r| r.duration_ms)
                                    .unwrap_or(0),
                                outcome: if step.passed() { "通过" } else { "失败" }.into(),
                            };
                            if let Some(response) = &step.response {
                                if let Some(body) = &body {
                                    this.api.batch_responses.insert(
                                        step.request.id.clone(),
                                        BatchResponse {
                                            metadata: response.clone(),
                                            body: body.clone(),
                                        },
                                    );
                                } else {
                                    this.api
                                        .responses
                                        .insert(step.request.id.clone(), response.clone());
                                }
                            }
                            this.api
                                .verdicts
                                .insert(step.request.id.clone(), step.verdicts.clone());
                            if let Some(error) = &step.error {
                                this.api
                                    .request_errors
                                    .insert(step.request.id.clone(), error.clone());
                            }
                            let is_active_request =
                                this.api.saved.active_request.as_ref() == Some(&step.request.id);
                            this.api.steps.push(step);
                            this.api.message = format!(
                                "正在执行：已完成 {}，其中 {passed} 个通过",
                                this.api.steps.len()
                            );
                            if is_active_request {
                                this.api_refresh_output(window, cx);
                            }
                            this.api_write_history(
                                HistoryMutation::Append(entry, body),
                                window,
                                cx,
                            );
                        }
                        ApiEvent::Done(error) => {
                            this.api.busy = false;
                            this.api.batch_end = if error.is_some() {
                                BatchEnd::Failed
                            } else if this.api.steps.len() < this.api.batch_names.len() {
                                BatchEnd::Stopped
                            } else {
                                BatchEnd::Completed
                            };
                            this.api.message =
                                format!("执行完成：{passed}/{} 通过", this.api.steps.len());
                            this.api.error = passed != this.api.steps.len();
                            if let Some(error) = error {
                                this.api.result(Err(error));
                            }
                        }
                    }
                    cx.notify();
                });
            }
            if !finished {
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.api.generation == generation {
                        this.api.busy = false;
                        this.api.batch_end = BatchEnd::Failed;
                        this.api.message = "HTTP 后台任务异常终止".into();
                        this.api.error = true;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn api_add_row(&mut self, kind: &str, window: &mut Window, cx: &mut Context<Self>) {
        if kind == "environment" {
            if let Some(e) = &mut self.api.environment {
                e.rows.push(row(
                    "environment",
                    ApiField::default(),
                    Change::Environment,
                    &mut e._subscriptions,
                    window,
                    cx,
                ));
            }
            self.api_changed(Change::Environment, window, cx);
            return;
        }
        if let Some(e) = &mut self.api.editor {
            let change = Change::Request(e.id.clone(), false);
            if kind == "assertion" {
                e.assertions.push(assertion(
                    Assertion::default(),
                    change.clone(),
                    &mut e._subscriptions,
                    window,
                    cx,
                ));
            } else {
                let r = row(
                    kind,
                    ApiField::default(),
                    change.clone(),
                    &mut e._subscriptions,
                    window,
                    cx,
                );
                match kind {
                    "query" => e.query.push(r),
                    "headers" => e.headers.push(r),
                    _ => e.form.push(r),
                }
            }
            self.api_changed(change, window, cx);
        }
    }
    fn api_edit_row(
        &mut self,
        kind: &str,
        index: usize,
        action: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let e = self.api.editor.as_mut();
        let rows = if kind == "environment" {
            self.api.environment.as_mut().map(|e| &mut e.rows)
        } else {
            e.map(|e| match kind {
                "query" => &mut e.query,
                "headers" => &mut e.headers,
                _ => &mut e.form,
            })
        };
        if let Some(rows) = rows {
            if index >= rows.len() {
                return;
            }
            if action == "delete" {
                rows.remove(index);
            } else {
                let r = &mut rows[index];
                match action {
                    "enabled" => r.value.enabled = !r.value.enabled,
                    "secret" if kind == "environment" => {
                        r.value.secret = !r.value.secret;
                        r.input
                            .update(cx, |s, cx| s.set_masked(r.value.sensitive(), window, cx));
                    }
                    "encoded-name" => r.value.name_encoded = !r.value.name_encoded,
                    "encoded-value" => r.value.value_encoded = !r.value.value_encoded,
                    "file" => r.value.file = !r.value.file,
                    _ => (),
                }
            }
        }
        let change = if kind == "environment" {
            Change::Environment
        } else {
            Change::Request(
                self.api
                    .editor
                    .as_ref()
                    .map(|e| e.id.clone())
                    .unwrap_or_default(),
                false,
            )
        };
        self.api_changed(change, window, cx);
    }
    fn api_select_environment(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .api
            .saved
            .current_environment()
            .is_some_and(|env| env.id != id)
        {
            let previous = self.api.saved.environment_variables().to_vec();
            self.api.saved.active_environment = Some(id.to_owned());
            self.api.cancel();
            self.api_assertion_environment_changed(&previous, cx);
            self.persist(cx);
            cx.notify();
        }
    }
    fn api_confirm_delete_environment(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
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

    fn api_write_environments(
        &mut self,
        mut saved: SavedApi,
        deleting: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        saved.active_environment = saved.current_environment().map(|env| env.id.clone());
        let snapshot = self.workspace_snapshot(saved);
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
                if let Err(error) = result.context(label) {
                    this.api.result(Err(error));
                    return;
                }
                let previous = this.api.saved.environment_variables().to_vec();
                let changed = this.api.saved.current_environment()
                    != this.workspace.api.current_environment();
                this.api
                    .saved
                    .environments
                    .clone_from(&this.workspace.api.environments);
                this.api
                    .saved
                    .active_environment
                    .clone_from(&this.workspace.api.active_environment);
                if !deleting || changed {
                    this.api.cancel();
                    this.api_assertion_environment_changed(&previous, cx);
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
    fn api_new_environment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let env = api::Environment {
            id: api::id(),
            name: tr("新建环境").into(),
            variables: vec![],
        };
        self.api.environment = Some(EnvironmentEditor::new(&env, window, cx));
        self.api_open_page(Page::Environments, window, cx);
    }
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
    fn api_resource_form(
        &mut self,
        operation: ResourceOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.request_saving(cx) {
            return;
        }
        let id = match &operation {
            ResourceOperation::Create(_) | ResourceOperation::SaveHistoryAs(_) => None,
            ResourceOperation::Edit(id)
            | ResourceOperation::Move(id)
            | ResourceOperation::Rename(id)
            | ResourceOperation::Copy(id)
            | ResourceOperation::SaveAs(id) => Some(id),
        };
        let container = self.api.saved.containers.iter().find(|c| Some(&c.id) == id);
        let request = match &operation {
            ResourceOperation::SaveAs(id) => self.api.request_by_id(id),
            ResourceOperation::SaveHistoryAs(id) => self
                .api
                .history_entry()
                .filter(|entry| &entry.id == id)
                .map(|entry| &entry.request),
            _ => self.api.saved.requests.iter().find(|r| Some(&r.id) == id),
        };
        let is_request = request.is_some();
        let kind = match operation {
            ResourceOperation::Create(kind) => Some(kind),
            _ => container.map(|c| c.kind),
        };
        let (mut name, description, parent) = if let Some(c) = container {
            (c.name.clone(), c.description.clone(), c.parent.clone())
        } else if let Some(r) = request {
            (r.name.clone(), String::new(), r.parent.clone())
        } else {
            (
                match kind {
                    Some(ContainerKind::Service) => "新建服务",
                    _ => "",
                }
                .into(),
                String::new(),
                if kind == Some(ContainerKind::Project) {
                    None
                } else {
                    self.api.project_parent()
                },
            )
        };
        let mut parents = Vec::new();
        let mut labels = Vec::new();
        let renaming = matches!(operation, ResourceOperation::Rename(_));
        if kind == Some(ContainerKind::Project) {
            parents.push(None);
            labels.push(SharedString::from("请求库"));
        }
        if !renaming {
            for c in &self.api.saved.containers {
                if (is_request
                    || (kind == Some(ContainerKind::Service) && c.kind == ContainerKind::Project))
                    && Some(&c.id) != id
                {
                    parents.push(Some(c.id.clone()));
                    let prefix = c
                        .parent
                        .as_ref()
                        .and_then(|id| self.api.saved.containers.iter().find(|p| &p.id == id))
                        .map(|p| format!("{} / ", p.name))
                        .unwrap_or_default();
                    labels.push(format!("{prefix}{}", c.name).into());
                }
            }
            if parents.is_empty() {
                self.api_resource_form(
                    ResourceOperation::Create(ContainerKind::Project),
                    window,
                    cx,
                );
                return;
            }
        }
        if matches!(
            operation,
            ResourceOperation::Copy(_) | ResourceOperation::SaveAs(_)
        ) {
            name.push_str(bilingual(" 副本", " copy"));
        }
        let selected = parents.iter().position(|p| p == &parent).unwrap_or(0);
        let form = ResourceEditor {
            name: (!matches!(operation, ResourceOperation::Move(_))).then(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr("请输入名称"))
                        .default_value(name)
                })
            }),
            description: (!is_request).then(|| {
                cx.new(|cx| {
                    EditorState::new(window, cx)
                        .language("markdown")
                        .line_number(false)
                        .placeholder(tr("添加说明（可选）"))
                        .default_value(description)
                })
            }),
            parent: (!renaming).then(|| {
                cx.new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx))
            }),
            parents,
            operation,
        };
        if let Some(name) = &form.name {
            name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(parent) = &form.parent {
            parent.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.api.resource = Some(form);
        self.api.page = Page::Requests;
        self.api.action = None;
        self.api.message.clear();
        self.api.error = false;
        cx.notify();
    }
    fn api_save_resource(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.api.resource else {
            return;
        };
        let name = form
            .name
            .as_ref()
            .map(|name| name.read(cx).value().to_string());
        if name.as_ref().is_some_and(|name| name.trim().is_empty()) {
            self.api.message = "名称不能为空".into();
            self.api.error = true;
            cx.notify();
            return;
        }
        let parent = form.parent.as_ref().and_then(|parent| {
            let index = parent.read(cx).selected_index(cx).map_or(0, |i| i.row);
            form.parents[index].clone()
        });
        let moving = matches!(form.operation, ResourceOperation::Move(_));
        let renaming = matches!(form.operation, ResourceOperation::Rename(_));
        let mut next = self.api.snapshot();
        let description = form
            .description
            .as_ref()
            .map(|editor| editor.read(cx).value().to_string())
            .unwrap_or_default();
        let resource_id = match &form.operation {
            ResourceOperation::SaveHistoryAs(id) => {
                let id = id.clone();
                let result = (|| -> Result<()> {
                    let entry = self
                        .api
                        .history_entry()
                        .filter(|h| h.id == id)
                        .context("历史记录不存在")?;
                    let mut request = entry.request.clone();
                    request.id = api::id();
                    request.name = name.context("请求名称不能为空")?;
                    request.parent = parent;
                    next.request_outputs
                        .insert(request.id.clone(), entry.output.clone());
                    next.requests.push(request);
                    self.api_write_requests(next, window, cx, |this, result, window, cx| {
                        if let Err(error) = result.context("另存为请求失败") {
                            this.api.result(Err(error));
                            return;
                        }
                        this.api_close_overlay();
                        this.api.message = tr("已另存到请求库").into();
                        this.api.focus(window, cx);
                    });
                    Ok(())
                })();
                self.api.result(result);
                cx.notify();
                return;
            }
            ResourceOperation::SaveAs(source) => {
                let source = source.clone();
                let result = name
                    .context("请求名称不能为空")
                    .and_then(|name| self.api_save_request_as(&source, name, parent, window, cx));
                self.api.result(result);
                cx.notify();
                return;
            }
            ResourceOperation::Create(_) => Ok(api::id()),
            ResourceOperation::Edit(id)
            | ResourceOperation::Move(id)
            | ResourceOperation::Rename(id) => Ok(id.clone()),
            ResourceOperation::Copy(id) => next.duplicate_resource(id),
        };
        let result = resource_id.and_then(|resource_id| {
            if let ResourceOperation::Create(kind) = form.operation {
                next.containers.push(api::Container {
                    id: resource_id.clone(),
                    name: name.context("名称不能为空")?,
                    parent,
                    description,
                    kind,
                });
            } else {
                if let Some(name) = name {
                    if let Some(c) = next.containers.iter_mut().find(|c| c.id == resource_id) {
                        c.name = name;
                        c.description = description;
                    } else {
                        next.requests
                            .iter_mut()
                            .find(|r| r.id == resource_id)
                            .context("资源不存在")?
                            .name = name;
                    }
                }
                if !renaming {
                    next.move_resource(&resource_id, parent)?;
                }
            }
            Ok(resource_id)
        });
        match result {
            Ok(id) => self.api_write_requests(next, window, cx, move |this, result, window, cx| {
                if let Err(error) = result.context("保存资源失败") {
                    this.api.result(Err(error));
                    return;
                }
                this.api_resource_saved(id, moving, renaming, window, cx);
            }),
            Err(error) => {
                self.api.result(Err(error));
                cx.notify();
            }
        }
    }
    fn api_resource_saved(
        &mut self,
        resource_id: String,
        moving: bool,
        renaming: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let updated = self.api.saved.requests.iter().find(|r| r.id == resource_id);
        if let Some(updated) = updated
            && self.api.saved.active_request.as_deref() == Some(&resource_id)
        {
            if let Some(edited) = &mut self.api.edited {
                if renaming {
                    edited.name.clone_from(&updated.name);
                }
                edited.parent.clone_from(&updated.parent);
            }
            if renaming && let Some(editor) = &self.api.editor {
                editor.name.update(cx, |input, cx| {
                    input.set_value(updated.name.clone(), window, cx)
                });
            }
        }
        self.api.selected_container = if moving {
            updated.and_then(|r| r.parent.clone())
        } else {
            self.api
                .saved
                .containers
                .iter()
                .find(|c| c.id == resource_id)
                .map(|c| c.id.clone())
                .or_else(|| self.api.request().and_then(|r| r.parent.clone()))
        };
        let destination_project = if moving {
            self.api
                .saved
                .containers
                .iter()
                .find(|c| Some(&c.id) == self.api.selected_container.as_ref())
                .and_then(|c| c.parent.as_ref())
        } else {
            None
        };
        for collapsed in [&mut self.api.collapsed, &mut self.api.search_collapsed] {
            collapsed.retain(|id| {
                Some(id) != self.api.selected_container.as_ref() && Some(id) != destination_project
            });
        }
        self.api.resource = None;
        self.api.cancel();
        self.api.message.clear();
        self.api.error = false;
        self.api.focus(window, cx);
        cx.notify();
    }
    fn api_resource_action(
        &mut self,
        action: ResourceAction,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.request_saving(cx) {
            return;
        }
        self.api_open_page(Page::Requests, window, cx);
        self.api.action = Some((action, id.clone()));
        if matches!(action, ResourceAction::Run) {
            self.api.error = false;
            match self.api.saved.run_order(&id) {
                Ok(requests) => {
                    self.api.batch_plan = Some(BatchPlan {
                        requests: requests
                            .into_iter()
                            .map(|request| (request, true))
                            .collect(),
                        stop_on_failure: false,
                    })
                }
                Err(error) => self.api.result(Err(error)),
            }
        }
        if matches!(action, ResourceAction::Curl) {
            let result = self.api_sync_request(false, window, cx).and_then(|()| {
                let request = self.api.request_by_id(&id).context("请求不存在")?;
                api::transport::curl(request, self.api.saved.environment_variables())
            });
            let source = match result {
                Ok(source) => source,
                Err(error) => {
                    self.api.result(Err(error));
                    String::new()
                }
            };
            self.api
                .action_output
                .update(cx, |s, cx| s.set_value(source, window, cx));
        }
        cx.notify();
    }
    fn api_confirm_resource_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((action, id)) = self.api.action.clone() else {
            return;
        };
        match action {
            ResourceAction::Delete => {
                let active = self.api.saved.active_request.clone();
                let tabs = self.api.saved.open_tabs.clone();
                let mut saved = self.api.snapshot();
                if let Err(error) = saved.remove_resource(&id) {
                    self.api_close_overlay();
                    self.api.result(Err(error));
                    cx.notify();
                    return;
                }
                self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
                    this.api_close_overlay();
                    if let Err(error) = result {
                        this.api.result(Err(error));
                        return;
                    }
                    this.api.cancel();
                    this.api.selected_container = None;
                    this.api_reconcile_requests(active, tabs, window, cx);
                    this.api.focus(window, cx);
                });
            }
            ResourceAction::Run => {
                let Some(plan) = self.api.batch_plan.take() else {
                    return;
                };
                self.api_close_overlay();
                self.api.focus(window, cx);
                let requests = plan
                    .requests
                    .into_iter()
                    .filter_map(|(request, enabled)| enabled.then_some(request))
                    .collect();
                self.api_run(requests, true, plan.stop_on_failure, window, cx);
            }
            ResourceAction::Curl => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.api.action_output.read(cx).value().into(),
                ));
                self.api.message = "已复制 cURL（包含当前会话值）".into();
                self.api.error = false;
            }
            ResourceAction::DeleteHistory | ResourceAction::ClearHistory => {
                let clear = matches!(action, ResourceAction::ClearHistory);
                let change = if clear {
                    HistoryMutation::Clear
                } else {
                    HistoryMutation::Delete(id)
                };
                self.api_write_history(change, window, cx);
                self.api_close_overlay();
                self.api.focus(window, cx);
            }
            ResourceAction::ClearHistoryRange => {
                if let Some(range) = self.api.history_list.range.clone() {
                    self.api_write_history(HistoryMutation::ClearRange(range), window, cx);
                }
                self.api_close_overlay();
                self.api.focus(window, cx);
            }
            ResourceAction::DownloadResponse { history } => {
                let response = if history {
                    self.api
                        .history_entry()
                        .filter(|entry| entry.id == id)
                        .and_then(|entry| entry.output.response.as_ref())
                } else {
                    self.api.responses.get(&id)
                };
                if let Some(response) = response {
                    let pretty = if history {
                        self.api
                            .history_detail
                            .as_ref()
                            .filter(|_| self.api.selected_history.as_deref() == Some(&id))
                            .and_then(|detail| detail.response.pretty_text(response, false, cx))
                    } else {
                        self.api.pretty_response_text(&id, response, cx)
                    }
                    .filter(|text| !response_has_binary_body(response) && text != &response.text());
                    let (bytes, filename) = match pretty {
                        Some(text) => (Arc::from(text.into_bytes()), "response.txt"),
                        None => (response.body.clone(), "response.bin"),
                    };
                    self.api_save_bytes(bytes, filename, window, cx);
                }
            }
            ResourceAction::ResponseToBody => {
                self.api_response_to_body(&id, window, cx);
            }
            ResourceAction::LeaveRequest => self.api_finish_navigation(false, window, cx),
        }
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
            self.api_resource_form(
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
    fn api_file_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.api.import else {
            return;
        };
        if form.busy() || form.source != Some(ImportSource::File) {
            return;
        }
        let prompt = dialogs::open_file("导入 API 文件", cx);
        form.picker = Some(cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(form) = &mut this.api.import else {
                    return;
                };
                form.picker = None;
                match selected {
                    Ok(Some(file)) => {
                        form.file = Some(file);
                        this.api.transfer_error = None;
                    }
                    Ok(None) => {}
                    Err(error) => this
                        .api
                        .transfer_result(Err(error).context(tr("打开文件失败"))),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn api_import_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.api.import else {
            return;
        };
        let Some(format) = form.format.filter(|_| !form.busy()) else {
            return;
        };
        let url = self.api.import_url.read(cx).value().trim().to_owned();
        let file = match form.source {
            Some(ImportSource::File) if form.file.is_some() => form.file.clone(),
            Some(ImportSource::Url) if !url.is_empty() => None,
            _ => return,
        };
        let replace = form.replace;
        let cancel = form.cancel.clone();
        let settings = self.api.saved.settings.clone();
        let (sender, receiver) = oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("devkit-api-import".into())
            .spawn(move || {
                let result = (|| -> Result<ImportReport> {
                    let (source, document_url) = if let Some(file) = file {
                        (
                            std::fs::read_to_string(file).context("读取 API 导入文件失败")?,
                            None,
                        )
                    } else {
                        let request = api::Request {
                            url,
                            method: "GET".into(),
                            cookies: false,
                            ..api::Request::default()
                        };
                        let response =
                            Session::default().execute(&request, &settings, &[], &cancel)?;
                        ensure!(
                            (200..300).contains(&response.status),
                            "导入地址返回 HTTP {}",
                            response.status
                        );
                        let document_url =
                            url::Url::parse(&response.url).context("导入文档地址无效")?;
                        (response.text(), Some(document_url))
                    };
                    api::exchange::import_as(&source, document_url.as_ref(), format)
                })();
                let _ = sender.send(result);
            });
        if let Err(error) = spawned {
            self.api
                .transfer_result(Err(error).context(tr("无法启动导入")));
            cx.notify();
            return;
        }
        self.api.transfer_error = None;
        form.worker = Some(cx.spawn_in(window, async move |view, cx| {
            let result = receiver
                .await
                .context(tr("导入任务异常结束"))
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = &mut this.api.import else {
                    return;
                };
                form.worker = None;
                let result =
                    result.and_then(|report| this.api_commit_import(report, replace, window, cx));
                if let Err(error) = result {
                    this.api.transfer_result(Err(error));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn api_commit_import(
        &mut self,
        report: ImportReport,
        replace: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let mut saved = self.api.snapshot();
        let active = saved.active_request.clone();
        let tabs = saved.open_tabs.clone();
        api::exchange::merge(&mut saved, &report, replace)?;
        ensure!(
            !self.api.request_changed()
                || saved
                    .requests
                    .iter()
                    .any(|request| Some(&request.id) == active.as_ref()),
            "{}",
            tr("同名项目中有未保存的请求，请先保存请求或取消覆盖")
        );
        let warnings = report.warnings;
        self.api_write_requests(saved, window, cx, move |this, result, window, cx| {
            if let Err(error) = result.context(tr("保存导入结果失败")) {
                this.api.transfer_result(Err(error));
                return;
            }
            this.api.cancel();
            this.api_close_overlay();
            this.api_reconcile_requests(active, tabs, window, cx);
            this.api.focus(window, cx);
            this.api.message = tr("导入成功").into();
            if !warnings.is_empty() {
                this.api.message.push('\n');
                this.api.message.push_str(&warnings.join("\n"));
            }
        });
        Ok(())
    }
    fn api_export_apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.api.export else {
            return;
        };
        if form.projects.is_empty() || form.save.is_some() {
            return;
        }
        let source =
            match api::exchange::export_projects(&self.api.saved, &form.projects, form.format) {
                Ok(source) => source,
                Err(error) => {
                    self.api.transfer_result(Err(error));
                    cx.notify();
                    return;
                }
            };
        self.api.transfer_error = None;
        let prompt = dialogs::save_file(form.format.export_filename(), cx);
        form.save = Some(cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = &mut this.api.export else {
                    return;
                };
                form.save = None;
                let result = selected
                    .and_then(|path| {
                        path.map(|path| write_api_file(&path, source.as_bytes()))
                            .transpose()
                    })
                    .context(tr("保存导出文件失败"));
                match result {
                    Ok(Some(())) => {
                        this.api_close_overlay();
                        this.api.focus(window, cx);
                        this.api.message = tr("导出成功").into();
                    }
                    Ok(None) => {}
                    Err(error) => this.api.transfer_result(Err(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn api_save_bytes(
        &mut self,
        bytes: impl AsRef<[u8]> + Send + 'static,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = dialogs::save_file(name, cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = match prompt.await {
                Ok(Some(path)) => {
                    let _ = view.update_in(cx, |this, _, cx| {
                        this.api.file_saves += 1;
                        cx.notify();
                    });
                    let result = cx
                        .background_spawn(async move { write_api_file(&path, bytes.as_ref()) })
                        .await;
                    let _ = view.update_in(cx, |this, _, _| this.api.file_saves -= 1);
                    result.map(|()| true)
                }
                Ok(None) => Ok(false),
                Err(error) => Err(error),
            };
            let _ = view.update_in(cx, |this, _, cx| {
                match selected {
                    Ok(true) => {
                        this.api.message = "文件已保存".into();
                        this.api.error = false;
                    }
                    Ok(false) => {}
                    Err(error) => this.api.result(Err(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn api_pick_upload(
        &mut self,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let generation = self.api.generation;
        let Some(request_id) = self.api.saved.active_request.clone() else {
            return;
        };
        let prompt = dialogs::open_file("选择上传文件", cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.api.generation != generation
                    || this.api.saved.active_request.as_ref() != Some(&request_id)
                {
                    return;
                }
                let result = (|| -> Result<()> {
                    if let Some(path) = selected? {
                        if let Some(index) = index {
                            if let Some(row) =
                                this.api.editor.as_mut().and_then(|e| e.form.get_mut(index))
                            {
                                row.value.path = Some(path);
                            }
                        } else if let Some(r) = this.api.request_mut(&request_id) {
                            r.body.path = Some(path);
                            r.body.binary = None;
                        }
                        this.api_changed(Change::Request(request_id.clone(), false), window, cx);
                    }
                    Ok(())
                })();
                this.api.result(result);
                cx.notify();
            });
        })
        .detach();
    }
}
fn parse_raw_headers(source: &str) -> Result<Vec<ApiField>> {
    source
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(|line| {
            let (name, value) = line.split_once(':').context("请求头每行需为 Name: Value")?;
            ensure!(!name.trim().is_empty(), "请求头名称不能为空");
            Ok(ApiField::new(name.trim(), value.trim()))
        })
        .collect()
}
fn updated_raw_headers(source: &str, previous: &[ApiField]) -> Result<Vec<ApiField>> {
    let mut headers = parse_raw_headers(source)?;
    if source == raw_header_text(previous) {
        return Ok(previous.to_vec());
    }
    for field in &mut headers {
        if let Some(old) = previous
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case(&field.name))
        {
            field.secret = old.sensitive();
        }
    }
    Ok(headers)
}
fn raw_header_text(headers: &[ApiField]) -> String {
    headers
        .iter()
        .filter(|f| f.enabled)
        .map(|f| format!("{}: {}", f.name, f.value))
        .collect::<Vec<_>>()
        .join("\n")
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
