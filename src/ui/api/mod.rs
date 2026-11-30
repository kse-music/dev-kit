use super::*;
use anyhow::{Context as _, Result, ensure};
use devkit::api::{
    self, AuthKind, BodyKind, ContainerKind, Field as ApiField, SavedApi,
    assertions::{Assertion, Operator, Target, Verdict},
    exchange::ImportReport,
    expressions::Evaluation,
    transport::{Session, Step},
};
use futures::StreamExt;

#[cfg(test)]
mod tests;
mod views;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Requests,
    Environments,
    Import,
    Export,
    Cookies,
}
#[derive(Clone, Copy)]
enum ResourceAction {
    Delete,
    Run,
    Curl,
    DeleteHistory,
    ClearHistory,
    CopyResponse,
    DownloadResponse,
    ResponseToBody,
    CloseDraft,
    CloseWorkspace,
}
#[derive(Clone)]
enum Change {
    Request(String, bool),
    Environment,
    General,
    Import,
}
struct Row {
    value: ApiField,
    name: Entity<InputState>,
    input: Entity<InputState>,
    filename: Entity<InputState>,
    content_type: Entity<InputState>,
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
    Step(Step),
    Done,
}
struct RequestEditor {
    id: String,
    name: Entity<InputState>,
    url: Entity<InputState>,
    method: Entity<ChoiceState>,
    body_kind: Entity<ChoiceState>,
    body: Entity<EditorState>,
    description: Entity<EditorState>,
    raw_headers: Entity<EditorState>,
    raw: bool,
    query: Vec<Row>,
    headers: Vec<Row>,
    form: Vec<Row>,
    assertions: Vec<AssertionRow>,
    auth_kind: Entity<ChoiceState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    token: Entity<InputState>,
    key_name: Entity<InputState>,
    timeout: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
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
struct ResourceEditor {
    id: Option<String>,
    copy_from: Option<String>,
    kind: ContainerKind,
    name: Entity<InputState>,
    description: Entity<EditorState>,
    parent: Entity<ChoiceState>,
    parents: Vec<Option<String>>,
}
#[derive(Clone)]
enum ExpressionTarget {
    Input(Entity<InputState>),
    Editor(Entity<EditorState>),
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
pub(super) struct ApiState {
    pub(super) saved: SavedApi,
    drafts: BTreeMap<String, api::Request>,
    editor: Option<RequestEditor>,
    environment: Option<EnvironmentEditor>,
    resource: Option<ResourceEditor>,
    page: Page,
    history_open: bool,
    selected_history: Option<String>,
    action: Option<(ResourceAction, String)>,
    action_output: Entity<EditorState>,
    dialog_focus: FocusHandle,
    section: &'static str,
    response_view: String,
    selected_container: Option<String>,
    collapsed: Vec<String>,
    search: Entity<InputState>,
    source: Entity<EditorState>,
    import_url: Entity<InputState>,
    import: Option<ImportReport>,
    replace: bool,
    export_ids: Vec<String>,
    expression: Entity<InputState>,
    expression_target: Option<ExpressionTarget>,
    expression_return: (Page, &'static str),
    setting_methods: Entity<InputState>,
    setting_timeout: Entity<InputState>,
    cookie_url: Entity<InputState>,
    cookie_value: Entity<InputState>,
    output: Entity<EditorState>,
    pub(super) responses: BTreeMap<String, api::Response>,
    history_responses: BTreeMap<String, api::Response>,
    verdicts: BTreeMap<String, Vec<Verdict>>,
    steps: Vec<Step>,
    session: Arc<Session>,
    pub(super) busy: bool,
    cancel: Arc<AtomicBool>,
    generation: u64,
    message: String,
    error: bool,
    image: Option<PathBuf>,
    _subscriptions: Vec<Subscription>,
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
    value_input.update(cx, |state, cx| {
        state.set_masked(value.sensitive(), window, cx)
    });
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
        Target::ALL.iter().map(|t| t.label().into()).collect(),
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
        Operator::ALL.iter().map(|t| t.label().into()).collect(),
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
        let query = api::query_string(&request.query);
        let url = if query.is_empty() {
            request.url.clone()
        } else {
            format!("{}?{}", request.url, query)
        };
        let body_kind = choice(
            BodyKind::ALL.iter().map(|k| k.label().into()).collect(),
            BodyKind::ALL
                .iter()
                .position(|&k| k == request.body.kind)
                .unwrap_or(0),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        let username = input(
            request.auth.username.clone(),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        let password = input(
            request.auth.password.clone(),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        password.update(cx, |s, cx| s.set_masked(true, window, cx));
        let token = input(
            request.auth.token.clone(),
            change.clone(),
            &mut subscriptions,
            window,
            cx,
        );
        token.update(cx, |s, cx| s.set_masked(true, window, cx));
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
                url,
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
                match request.body.kind {
                    BodyKind::Json => "json",
                    BodyKind::Xml => "xml",
                    BodyKind::Html => "html",
                    _ => "text",
                },
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            description: editor(
                request.description.clone(),
                "markdown",
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw_headers: editor(
                request.raw_headers.clone().unwrap_or_else(|| {
                    request
                        .headers
                        .iter()
                        .filter(|f| f.enabled)
                        .map(|f| format!("{}: {}", f.name, f.value))
                        .collect::<Vec<_>>()
                        .join("\n")
                }),
                "text",
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            raw: request.raw_headers.is_some(),
            query: request
                .query
                .iter()
                .map(|f| row(f.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            headers: request
                .headers
                .iter()
                .map(|f| row(f.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            form: request
                .body
                .fields
                .iter()
                .map(|f| row(f.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            assertions: request
                .assertions
                .iter()
                .map(|a| assertion(a.clone(), change.clone(), &mut subscriptions, window, cx))
                .collect(),
            auth_kind: choice(
                ["无认证", "Basic", "Bearer Token", "API Key"]
                    .map(SharedString::from)
                    .to_vec(),
                match request.auth.kind {
                    AuthKind::None => 0,
                    AuthKind::Basic => 1,
                    AuthKind::Bearer => 2,
                    AuthKind::ApiKey => 3,
                },
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            username,
            password,
            token,
            key_name: input(
                request.auth.name.clone(),
                change.clone(),
                &mut subscriptions,
                window,
                cx,
            ),
            timeout: input(
                request
                    .timeout_ms
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
                change,
                &mut subscriptions,
                window,
                cx,
            ),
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
        Self {
            response_view: saved.settings.response_view.clone(),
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
            saved,
            drafts: BTreeMap::new(),
            editor: active_editor,
            environment: None,
            resource: None,
            page: Page::Requests,
            history_open: false,
            selected_history: None,
            action: None,
            action_output: cx.new(|cx| EditorState::new(window, cx).language("text")),
            dialog_focus: cx.focus_handle(),
            section: "Body",
            selected_container: None,
            collapsed: vec![],
            search: {
                let search = input("", Change::General, &mut subscriptions, window, cx);
                search.update(cx, |state, cx| {
                    state.set_placeholder("搜索请求名称或 URL", window, cx)
                });
                search
            },
            source: editor("", "json", Change::Import, &mut subscriptions, window, cx),
            import_url: input("", Change::General, &mut subscriptions, window, cx),
            import: None,
            replace: false,
            export_ids: vec![],
            expression: input("", Change::General, &mut subscriptions, window, cx),
            expression_target: None,
            expression_return: (Page::Requests, "Body"),
            cookie_url: input("", Change::General, &mut subscriptions, window, cx),
            cookie_value: input("", Change::General, &mut subscriptions, window, cx),
            output: cx.new(|cx| EditorState::new(window, cx).language("json")),
            responses: BTreeMap::new(),
            history_responses: BTreeMap::new(),
            verdicts: BTreeMap::new(),
            steps: vec![],
            session: Arc::new(Session::default()),
            busy: false,
            cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            message: String::new(),
            error: false,
            image: None,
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
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(e) = &self.editor {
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
        self.drafts
            .get(id)
            .or_else(|| self.saved.requests.iter().find(|r| r.id == id))
    }
    fn request_mut(&mut self, id: &str) -> Option<&mut api::Request> {
        self.drafts
            .get_mut(id)
            .or_else(|| self.saved.requests.iter_mut().find(|r| r.id == id))
    }
    fn runtime(&self) -> SavedApi {
        let mut api = self.saved.clone();
        api.requests.extend(self.drafts.values().cloned());
        api
    }
    fn rewrite_draft_references(&mut self, previous: &SavedApi) {
        if self.drafts.is_empty() {
            return;
        }
        let mut before = previous.clone();
        before.requests.extend(self.drafts.values().cloned());
        let mut after = self.runtime();
        after.rewrite_reference_paths(&before);
        for request in after.requests {
            if let Some(draft) = self.drafts.get_mut(&request.id) {
                *draft = request;
            }
        }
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
        let parent = self.request_parent()?;
        let container = self.saved.containers.iter().find(|c| c.id == parent)?;
        match container.kind {
            ContainerKind::Project => Some(parent),
            ContainerKind::Service => container.parent.clone(),
        }
    }
    fn result(&mut self, result: Result<()>) {
        if let Err(error) = result {
            self.message = format!("{error:#}");
            self.error = true;
        }
    }
    fn cancel(&mut self) {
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
impl Workbench {
    fn save_api_settings(
        &mut self,
        settings: api::Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let previous = std::mem::replace(&mut self.api.saved.settings, settings);
        if let Err(error) = self.save_workspace(self.database.snapshot()) {
            self.api.saved.settings = previous.clone();
            self.workspace.api.settings = previous;
            return Err(error).context("保存 API 设置失败");
        }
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
            self.api.response_view = settings.response_view.clone();
            self.api_refresh_output(window, cx);
        }
        Ok(())
    }

    fn api_settings_result(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        self.settings_feedback = Some(match result {
            Ok(()) => ("API 设置已保存".into(), false),
            Err(error) => (format!("{error:#}"), true),
        });
        cx.notify();
    }

    pub(super) fn api_close_overlay(&mut self, cx: &mut Context<Self>) {
        if self.workspace.module == Module::Http {
            if self.api_modal_open() {
                self.api.message.clear();
                self.api.error = false;
            }
            self.api.resource = None;
            self.api.action = None;
            self.api.environment = None;
            self.api.page = Page::Requests;
            self.api.expression_target = None;
            if self.api.section == "表达式" {
                self.api.section = "Body";
            }
            cx.notify();
        }
    }
    pub(super) fn api_modal_open(&self) -> bool {
        self.workspace.module == Module::Http
            && (self.api.resource.is_some()
                || self.api.action.is_some()
                || self.api.page != Page::Requests)
    }
    fn api_open_page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.api.page = page;
        self.api.resource = None;
        self.api.action = None;
        self.api.message.clear();
        self.api.error = false;
        if page == Page::Environments && self.api.environment.is_none() {
            let id = self
                .api
                .saved
                .active_environment
                .clone()
                .or_else(|| self.api.saved.environments.first().map(|e| e.id.clone()));
            if let Some(id) = id {
                self.api_open_environment(&id, window, cx);
            }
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
                let result = self.api_sync_request(url_changed, window, cx);
                self.api.result(result);
                if self.api.busy {
                    self.api.cancel();
                    self.api.message = "编辑已取消正在执行的请求，结果不会覆盖当前内容".into();
                } else {
                    self.api.generation += 1;
                }
                self.api_revalidate();
                self.schedule_save(window, cx);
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
            Change::Import => self.api.import = None,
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
        let before_rename = self
            .api
            .editor
            .as_ref()
            .and_then(|e| {
                self.api
                    .saved
                    .requests
                    .iter()
                    .find(|r| r.id == e.id)
                    .filter(|r| r.name != e.name.read(cx).value().as_ref())
            })
            .map(|_| self.api.saved.clone());
        let Some(e) = &mut self.api.editor else {
            return Ok(());
        };
        let Some(r) = self
            .api
            .drafts
            .get_mut(&e.id)
            .or_else(|| self.api.saved.requests.iter_mut().find(|r| r.id == e.id))
        else {
            return Ok(());
        };
        r.name = e.name.read(cx).value().into();
        r.description = e.description.read(cx).value().into();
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
                let change = Change::Request(e.id.clone(), false);
                e.query = r
                    .query
                    .iter()
                    .map(|f| row(f.clone(), change.clone(), &mut e._subscriptions, window, cx))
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
        r.headers = if e.raw {
            let source = e.raw_headers.read(cx).value().to_string();
            r.raw_headers = Some(source.clone());
            let mut headers = parse_raw_headers(&source)?;
            for field in &mut headers {
                if let Some(old) = r
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case(&field.name))
                {
                    field.secret = old.secret;
                }
            }
            headers
        } else {
            r.raw_headers = None;
            e.headers.iter().map(|f| f.read(cx)).collect()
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
        r.auth.kind = match e
            .auth_kind
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)
        {
            1 => AuthKind::Basic,
            2 => AuthKind::Bearer,
            3 => AuthKind::ApiKey,
            _ => AuthKind::None,
        };
        r.auth.username = e.username.read(cx).value().into();
        r.auth.password = e.password.read(cx).value().into();
        r.auth.token = e.token.read(cx).value().into();
        r.auth.name = e.key_name.read(cx).value().into();
        let timeout = e.timeout.read(cx).value();
        r.timeout_ms = if timeout.trim().is_empty() {
            None
        } else {
            let value = timeout.parse::<u64>().context("请求超时应为毫秒数")?;
            ensure!(value > 0, "请求超时必须大于零");
            Some(value)
        };
        r.assertions = e.assertions.iter().map(|a| a.read(cx)).collect();
        for row in e.headers.iter().chain(&e.query).chain(&e.form) {
            let secret = row.read(cx).sensitive();
            row.input
                .update(cx, |s, cx| s.set_masked(secret, window, cx));
        }
        if let Some(before) = before_rename {
            self.api.saved.rewrite_reference_paths(&before);
            self.api.rewrite_draft_references(&before);
            if let Some(e) = &mut self.api.editor {
                if let Some(r) = self.api.saved.requests.iter().find(|r| r.id == e.id) {
                    let query = api::query_string(&r.query);
                    let url = if query.is_empty() {
                        r.url.clone()
                    } else {
                        format!("{}?{query}", r.url)
                    };
                    if e.url.read(cx).value().as_ref() != url {
                        e.url.update(cx, |s, cx| s.set_value(url, window, cx));
                    }
                    if e.body.read(cx).value().as_ref() != r.body.text {
                        e.body
                            .update(cx, |s, cx| s.set_value(r.body.text.clone(), window, cx));
                    }
                    if let Some(source) = &r.raw_headers {
                        e.raw_headers
                            .update(cx, |s, cx| s.set_value(source.clone(), window, cx));
                    }
                    for (row, field) in e
                        .headers
                        .iter_mut()
                        .zip(&r.headers)
                        .chain(e.query.iter_mut().zip(&r.query))
                        .chain(e.form.iter_mut().zip(&r.body.fields))
                    {
                        row.name
                            .update(cx, |s, cx| s.set_value(field.name.clone(), window, cx));
                        row.input
                            .update(cx, |s, cx| s.set_value(field.value.clone(), window, cx));
                    }
                    for (row, assertion) in e.assertions.iter_mut().zip(&r.assertions) {
                        row.expected.update(cx, |s, cx| {
                            s.set_value(assertion.expected.clone(), window, cx)
                        });
                    }
                }
            }
        }
        Ok(())
    }
    fn api_revalidate(&mut self) {
        let runtime = self.api.runtime();
        let evaluation = Evaluation::new(&runtime, &self.api.responses);
        if let Some(r) = self.api.request() {
            if let Some(response) = self.api.responses.get(&r.id) {
                self.api.verdicts.insert(
                    r.id.clone(),
                    api::assertions::evaluate_all(&r.assertions, response, &evaluation),
                );
            }
        }
    }
    fn api_open_request(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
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
            self.api.selected_history = None;
            self.api.expression_target = None;
            self.api.page = Page::Requests;
            self.api_refresh_output(window, cx);
            self.api.focus(window, cx);
            self.persist(cx);
            cx.notify();
        }
    }
    fn api_new_request(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.api.request_parent() else {
            self.api.message = "请先新建项目，再从项目菜单中新建请求".into();
            self.api.error = false;
            self.api_resource_form(None, ContainerKind::Project, window, cx);
            return;
        };
        let r = api::Request {
            parent: Some(parent),
            ..api::Request::default()
        };
        let id = r.id.clone();
        self.api.drafts.insert(id.clone(), r);
        self.api_open_request(&id, window, cx);
    }
    fn api_close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.drafts.contains_key(id) {
            self.api_resource_action(ResourceAction::CloseDraft, id.into(), window, cx);
            return;
        }
        self.api_finish_close_tab(id, window, cx);
    }
    fn api_finish_close_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.drafts.remove(id).is_some() {
            self.api.cancel();
            self.api.responses.remove(id);
            self.api.verdicts.remove(id);
        }
        self.api.saved.open_tabs.retain(|s| s != id);
        if self.api.saved.active_request.as_deref() == Some(id) {
            self.api.selected_history = None;
            self.api.saved.active_request = None;
            self.api.editor = None;
            if let Some(next) = self.api.saved.open_tabs.last().cloned() {
                self.api_open_request(&next, window, cx);
            }
        }
        self.persist(cx);
        cx.notify();
    }
    fn api_save_request(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let result = (|| -> Result<()> {
            if self.api.saved.active_request.as_deref() == Some(id) {
                self.api_sync_request(false, window, cx)?;
            }
            let request = self
                .api
                .drafts
                .get(id)
                .context("没有待保存的新请求")?
                .clone();
            ensure!(!request.name.trim().is_empty(), "请求名称不能为空");
            if let Some(headers) = &request.raw_headers {
                parse_raw_headers(headers)?;
            }
            let mut saved = self.api.snapshot();
            saved.requests.push(request.clone());
            saved.open_tabs = self
                .api
                .saved
                .open_tabs
                .iter()
                .filter(|id| saved.requests.iter().any(|r| &r.id == *id))
                .cloned()
                .collect();
            saved.active_request = self
                .api
                .saved
                .active_request
                .clone()
                .filter(|id| saved.requests.iter().any(|r| &r.id == id))
                .or_else(|| saved.open_tabs.last().cloned());
            saved.validate()?;
            ensure!(
                !(self.status_error && self.status.contains("原文件保留")),
                "原工作空间无法写入，请先修复工作空间文件"
            );
            let mut workspace = self.workspace.clone();
            workspace.tabs = self.tabs.iter().map(|t| t.draft.clone()).collect();
            workspace.database = self.database.snapshot();
            workspace.api = saved;
            self.store.save(&workspace).context("保存请求失败")?;
            self.workspace = workspace;
            self.api.saved.requests.push(request);
            self.api.drafts.remove(id);
            self.api.message = "请求已保存".into();
            self.api.error = false;
            Ok(())
        })();
        let success = result.is_ok();
        self.api.result(result);
        cx.notify();
        success
    }
    pub(super) fn guard_api_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.api.drafts.is_empty() {
            return true;
        }
        self.workspace.module = Module::Http;
        self.api_resource_action(ResourceAction::CloseWorkspace, String::new(), window, cx);
        false
    }
    fn api_refresh_output(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.api.image = None;
        let response = self
            .api
            .saved
            .active_request
            .as_ref()
            .and_then(|id| self.api.responses.get(id));
        let text = response
            .map(|r| match self.api.response_view.as_str() {
                "raw" => r.text(),
                "hex" => api::preview::hex(&r.body),
                "headers" => r
                    .headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                "sent" => r
                    .sent_headers
                    .iter()
                    .map(|(k, v)| format!("{k}: {v}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => api::preview::pretty(r),
            })
            .unwrap_or_default();
        if self.api.response_view == "preview" {
            if let Some(r) = response {
                if r.header("content-type").starts_with("image/") {
                    let path = self.preview_directory.path().join(format!(
                        "api-image-{}.{}",
                        api::id(),
                        match r
                            .header("content-type")
                            .split(';')
                            .next()
                            .unwrap_or_default()
                        {
                            "image/svg+xml" => "svg",
                            "image/jpeg" => "jpg",
                            "image/gif" => "gif",
                            "image/webp" => "webp",
                            _ => "png",
                        }
                    ));
                    match std::fs::write(&path, &r.body) {
                        Ok(()) => self.api.image = Some(path),
                        Err(e) => {
                            self.api.message = format!("写入预览失败：{e}");
                            self.api.error = true;
                        }
                    }
                }
            }
        }
        let language = if matches!(self.api.response_view.as_str(), "headers" | "sent" | "hex") {
            "text"
        } else if response.is_some_and(|r| r.header("content-type").contains("html")) {
            "html"
        } else if response.is_some_and(|r| r.header("content-type").contains("xml")) {
            "xml"
        } else {
            "json"
        };
        self.api.output.update(cx, |s, cx| {
            s.set_highlighter(language, cx);
            s.set_value(text, window, cx)
        });
    }
    pub(super) fn run_api(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.page != Page::Requests
            || self.api.resource.is_some()
            || self.api.action.is_some()
            || self.command_open
            || self.database.form_open()
        {
            return;
        }
        let Some(r) = self.api.request().cloned() else {
            return;
        };
        self.api_run(vec![r], false, window, cx);
    }
    fn api_run_container(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match self.api.saved.run_order(id) {
            Ok(requests) => {
                self.api_run(requests, false, window, cx);
            }
            Err(error) => {
                self.api.result(Err(error));
                cx.notify();
            }
        }
    }
    fn api_run(
        &mut self,
        requests: Vec<api::Request>,
        stop: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.api.busy || requests.is_empty() {
            return;
        }
        if let Err(e) = self.api_sync_request(false, window, cx) {
            self.api.result(Err(e));
            cx.notify();
            return;
        }
        for request in &requests {
            self.api.responses.remove(&request.id);
            self.api.verdicts.remove(&request.id);
        }
        self.api_refresh_output(window, cx);
        self.api.cancel();
        self.api.cancel = Arc::new(AtomicBool::new(false));
        self.api.busy = true;
        self.api.message = format!("正在执行 {} 个请求…", requests.len());
        self.api.error = false;
        self.api.steps.clear();
        let generation = self.api.generation;
        let cancel = self.api.cancel.clone();
        let api = self.api.runtime();
        let responses = self.api.responses.clone();
        let session = self.api.session.clone();
        let requests = requests
            .into_iter()
            .map(|r| self.api.request_by_id(&r.id).cloned().unwrap_or(r))
            .collect();
        let (sender, mut receiver) = futures::channel::mpsc::unbounded();
        let spawned = std::thread::Builder::new()
            .name("devkit-api".into())
            .spawn(move || {
                api::transport::run_with_progress(
                    &session,
                    &api,
                    requests,
                    &responses,
                    stop,
                    &cancel,
                    |step| {
                        let _ = sender.unbounded_send(ApiEvent::Step(step.clone()));
                    },
                );
                let _ = sender.unbounded_send(ApiEvent::Done);
            });
        if let Err(error) = spawned {
            self.api.busy = false;
            self.api.result(Err(error.into()));
            return;
        }
        cx.spawn_in(window, async move |view, cx| {
            let mut finished = false;
            while let Some(event) = receiver.next().await {
                let done = matches!(event, ApiEvent::Done);
                finished |= done;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.api.generation != generation {
                        return;
                    }
                    match event {
                        ApiEvent::Step(step) => {
                            let history_id = api::id();
                            this.api.saved.history.insert(
                                0,
                                api::History {
                                    id: history_id.clone(),
                                    timestamp: chrono::Local::now().to_rfc3339(),
                                    request: step.request.clone(),
                                    status: step.response.as_ref().map(|r| r.status),
                                    duration_ms: step
                                        .response
                                        .as_ref()
                                        .map(|r| r.duration_ms)
                                        .unwrap_or(0),
                                    outcome: if step.passed() { "通过" } else { "失败" }.into(),
                                },
                            );
                            if let Some(response) = &step.response {
                                this.api
                                    .responses
                                    .insert(step.request.id.clone(), response.clone());
                                this.api
                                    .history_responses
                                    .insert(history_id, response.clone());
                            }
                            this.api
                                .verdicts
                                .insert(step.request.id.clone(), step.verdicts.clone());
                            this.api.steps.push(step);
                            let passed = this.api.steps.iter().filter(|s| s.passed()).count();
                            this.api.message = format!(
                                "正在执行：已完成 {}，其中 {passed} 个通过",
                                this.api.steps.len()
                            );
                            this.api_refresh_output(window, cx);
                            this.persist(cx);
                        }
                        ApiEvent::Done => {
                            this.api.busy = false;
                            let passed = this.api.steps.iter().filter(|s| s.passed()).count();
                            this.api.message =
                                format!("执行完成：{passed}/{} 通过", this.api.steps.len());
                            this.api.error = passed != this.api.steps.len();
                        }
                    }
                    cx.notify();
                });
            }
            if !finished {
                let _ = view.update_in(cx, |this, _, cx| {
                    if this.api.generation == generation {
                        this.api.busy = false;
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
                    "secret" => {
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
    fn api_open_environment(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(env) = self.api.saved.environments.iter().find(|e| e.id == id) {
            self.api.environment = Some(EnvironmentEditor::new(env, window, cx));
            self.api.page = Page::Environments;
            self.api.message.clear();
            self.api.error = false;
            cx.notify();
        }
    }
    fn api_save_environment(&mut self, cx: &mut Context<Self>) {
        let result = (|| -> Result<()> {
            let e = self.api.environment.as_ref().context("没有待保存的环境")?;
            let env = api::Environment {
                id: e.id.clone(),
                name: e.name.read(cx).value().trim().into(),
                variables: e.rows.iter().map(|r| r.read(cx)).collect(),
            };
            ensure!(!env.name.is_empty(), "环境名称不能为空");
            let mut environments = self.api.saved.environments.clone();
            if let Some(existing) = environments.iter_mut().find(|v| v.id == env.id) {
                *existing = env;
            } else {
                environments.push(env);
            }
            ensure!(
                !(self.status_error && self.status.contains("原文件保留")),
                "原工作空间无法写入，请先修复工作空间文件"
            );
            let mut workspace = self.workspace.clone();
            workspace.tabs = self.tabs.iter().map(|t| t.draft.clone()).collect();
            workspace.database = self.database.snapshot();
            workspace.api = self.api.snapshot();
            workspace.api.environments = environments.clone();
            self.store.save(&workspace).context("保存环境失败")?;
            self.workspace = workspace;
            self.api.saved.environments = environments;
            self.api.cancel();
            self.api.message = "环境已保存".into();
            self.api.error = false;
            Ok(())
        })();
        self.api.result(result);
        cx.notify();
    }
    fn api_resource_form(
        &mut self,
        id: Option<String>,
        kind: ContainerKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_request = id
            .as_ref()
            .is_some_and(|id| self.api.saved.requests.iter().any(|r| &r.id == id));
        let kind = id
            .as_ref()
            .and_then(|id| self.api.saved.containers.iter().find(|c| &c.id == id))
            .map(|c| c.kind)
            .unwrap_or(kind);
        let (name, description, parent) = if let Some(c) = self
            .api
            .saved
            .containers
            .iter()
            .find(|c| Some(&c.id) == id.as_ref())
        {
            (c.name.clone(), c.description.clone(), c.parent.clone())
        } else if let Some(r) = self
            .api
            .saved
            .requests
            .iter()
            .find(|r| Some(&r.id) == id.as_ref())
        {
            (r.name.clone(), r.description.clone(), r.parent.clone())
        } else {
            (
                match kind {
                    ContainerKind::Project => "",
                    ContainerKind::Service => "新建服务",
                }
                .into(),
                String::new(),
                if kind == ContainerKind::Project {
                    None
                } else {
                    self.api.project_parent()
                },
            )
        };
        let mut parents = Vec::new();
        let mut labels = Vec::new();
        if !is_request && kind == ContainerKind::Project {
            parents.push(None);
            labels.push(SharedString::from("请求库"));
        }
        for c in &self.api.saved.containers {
            if (is_request || (kind == ContainerKind::Service && c.kind == ContainerKind::Project))
                && Some(&c.id) != id.as_ref()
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
            self.api_resource_form(None, ContainerKind::Project, window, cx);
            return;
        }
        let selected = parents.iter().position(|p| p == &parent).unwrap_or(0);
        self.api.resource = Some(ResourceEditor {
            id,
            copy_from: None,
            kind,
            name: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("请输入名称")
                    .default_value(name)
            }),
            description: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("markdown")
                    .line_number(false)
                    .placeholder("添加说明（可选）")
                    .default_value(description)
            }),
            parent: cx
                .new(|cx| SelectState::new(labels, Some(IndexPath::new(selected)), window, cx)),
            parents,
        });
        self.api.page = Page::Requests;
        self.api.action = None;
        self.api.message.clear();
        self.api.error = false;
        self.api
            .resource
            .as_ref()
            .unwrap()
            .name
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }
    fn api_copy_resource_form(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.api_resource_form(Some(id.clone()), ContainerKind::Project, window, cx);
        if let Some(form) = &mut self.api.resource {
            form.id = None;
            form.copy_from = Some(id);
            let name = format!("{} 副本", form.name.read(cx).value());
            form.name.update(cx, |s, cx| s.set_value(name, window, cx));
        }
    }
    fn api_save_resource(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.api.resource else {
            return;
        };
        let name = form.name.read(cx).value().to_string();
        if name.trim().is_empty() {
            self.api.message = "名称不能为空".into();
            self.api.error = true;
            cx.notify();
            return;
        }
        let parent = form.parents[form
            .parent
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .unwrap_or(0)]
        .clone();
        let mut next = self.api.saved.clone();
        let previous = next.clone();
        let refresh_editor = form.id.is_some();
        let mut resource_id = form.id.clone().unwrap_or_else(api::id);
        let result = (|| -> Result<()> {
            if let Some(source) = &form.copy_from {
                resource_id = next.duplicate_resource(source)?;
            }
            let previous = next.clone();
            if form.id.is_some() || form.copy_from.is_some() {
                if let Some(c) = next.containers.iter_mut().find(|c| c.id == resource_id) {
                    c.name = name;
                    c.description = form.description.read(cx).value().into();
                } else if let Some(r) = next.requests.iter_mut().find(|r| r.id == resource_id) {
                    r.name = name;
                    r.description = form.description.read(cx).value().into();
                }
                next.move_resource(&resource_id, parent)?;
                next.rewrite_reference_paths(&previous);
            } else {
                next.containers.push(api::Container {
                    id: resource_id.clone(),
                    name,
                    parent,
                    description: form.description.read(cx).value().into(),
                    kind: form.kind,
                    ..api::Container::default()
                });
                next.validate()?;
            }
            Ok(())
        })();
        if result.is_ok() {
            next.rewrite_reference_paths(&self.api.saved);
            self.api.saved = next;
            self.api.rewrite_draft_references(&previous);
            self.api.selected_container = self
                .api
                .saved
                .containers
                .iter()
                .find(|c| c.id == resource_id)
                .map(|c| c.id.clone())
                .or_else(|| self.api.request().and_then(|r| r.parent.clone()));
            self.api
                .collapsed
                .retain(|id| Some(id) != self.api.selected_container.as_ref());
            self.api.resource = None;
            self.api.cancel();
            self.api.message.clear();
            self.api.error = false;
            if refresh_editor && let Some(request) = self.api.request() {
                self.api.editor = Some(RequestEditor::new(
                    request,
                    &self.api.saved.settings.methods,
                    window,
                    cx,
                ));
            }
            self.persist(cx);
            self.api.focus(window, cx);
        }
        self.api.result(result);
        cx.notify();
    }
    fn api_resource_action(
        &mut self,
        action: ResourceAction,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.api_open_page(Page::Requests, window, cx);
        self.api.action = Some((action, id.clone()));
        if matches!(action, ResourceAction::Curl | ResourceAction::CopyResponse) {
            let result = (|| -> Result<String> {
                if matches!(action, ResourceAction::CopyResponse) {
                    return self
                        .api
                        .responses
                        .get(&id)
                        .map(api::preview::pretty)
                        .context("响应不存在");
                }
                let request = self.api.request_by_id(&id).context("请求不存在")?;
                api::transport::curl(
                    request,
                    &Evaluation::new(&self.api.runtime(), &self.api.responses),
                )
            })();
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
                self.api.cancel();
                self.api.saved.remove_resource(&id);
                self.api_close_overlay(cx);
                self.api.selected_container = None;
                self.api.editor = None;
                if let Some(next) = self.api.saved.active_request.clone() {
                    self.api_open_request(&next, window, cx);
                }
                self.persist(cx);
                self.api.focus(window, cx);
            }
            ResourceAction::Run => {
                self.api_close_overlay(cx);
                self.api.focus(window, cx);
                self.api_run_container(&id, window, cx);
            }
            ResourceAction::Curl | ResourceAction::CopyResponse => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.api.action_output.read(cx).value().into(),
                ));
                self.api.message = if matches!(action, ResourceAction::Curl) {
                    "已复制 cURL（包含当前会话值）"
                } else {
                    "已复制响应正文"
                }
                .into();
                self.api.error = false;
            }
            ResourceAction::DeleteHistory | ResourceAction::ClearHistory => {
                if matches!(action, ResourceAction::ClearHistory) {
                    self.api.saved.history.clear();
                    self.api.history_responses.clear();
                    self.api.selected_history = None;
                } else {
                    self.api.saved.history.retain(|h| h.id != id);
                    self.api.history_responses.remove(&id);
                    if self.api.selected_history.as_ref() == Some(&id) {
                        self.api.selected_history = None;
                    }
                }
                self.api_close_overlay(cx);
                self.persist(cx);
                self.api.focus(window, cx);
            }
            ResourceAction::DownloadResponse => {
                if let Some(response) = self.api.responses.get(&id) {
                    self.api_save_bytes(response.body.clone(), "response.bin", window, cx);
                }
            }
            ResourceAction::ResponseToBody => {
                self.api_response_to_body(&id, window, cx);
            }
            ResourceAction::CloseDraft => {
                self.api_close_overlay(cx);
                self.api_finish_close_tab(&id, window, cx);
            }
            ResourceAction::CloseWorkspace => {
                self.api.cancel();
                self.api.drafts.clear();
                self.api_close_overlay(cx);
                let clean = self.api.snapshot();
                self.api.saved.open_tabs = clean.open_tabs;
                self.api.saved.active_request = clean.active_request;
                self.api.editor = None;
                if let Some(id) = self.api.saved.active_request.clone() {
                    self.api_open_request(&id, window, cx);
                }
                if self.guard_database_close(window, cx) {
                    self.remember_window_size(window);
                    window.remove_window();
                }
            }
        }
        cx.notify();
    }
    fn api_restore_history(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.selected_history.as_deref() == Some(id) {
            return;
        }
        let Some(entry) = self.api.saved.history.iter().find(|h| h.id == id) else {
            return;
        };
        let mut request = entry.request.clone();
        request.id = api::id();
        request.parent = self.api.request_parent();
        if request.parent.is_none() {
            self.api_resource_form(None, ContainerKind::Project, window, cx);
            return;
        }
        let request_id = request.id.clone();
        self.api.drafts.insert(request_id.clone(), request);
        if let Some(response) = self.api.history_responses.get(id).cloned() {
            self.api.responses.insert(request_id.clone(), response);
        }
        self.api_open_request(&request_id, window, cx);
        self.api.selected_history = Some(id.into());
        cx.notify();
    }
    fn api_expression(&mut self, target: ExpressionTarget, cx: &mut Context<Self>) {
        self.api.expression_target = Some(target);
        self.api.expression_return = (self.api.page, self.api.section);
        self.api.page = Page::Requests;
        self.api.resource = None;
        self.api.section = "表达式";
        cx.notify();
    }
    fn api_insert_expression(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let expression = self.api.expression.read(cx).value().to_string();
        if let Some(target) = self.api.expression_target.clone() {
            match target {
                ExpressionTarget::Input(input) => input.update(cx, |s, cx| {
                    s.insert(expression, window, cx);
                    cx.emit(InputEvent::Change);
                }),
                ExpressionTarget::Editor(input) => input.update(cx, |s, cx| {
                    s.insert(expression, window, cx);
                    cx.emit(InputEvent::Change);
                }),
            }
            self.api.page = self.api.expression_return.0;
            self.api.section = self.api.expression_return.1;
        }
        cx.notify();
    }
    fn api_import_preview(&mut self, cx: &mut Context<Self>) {
        match api::exchange::import(self.api.source.read(cx).value().as_ref()) {
            Ok(report) => {
                self.api.message = format!(
                    "{}：{} 个请求、{} 个目录、{} 个环境",
                    report.format,
                    report.api.requests.len(),
                    report.api.containers.len(),
                    report.api.environments.len()
                );
                self.api.error = false;
                self.api.import = Some(report);
            }
            Err(error) => self.api.result(Err(error)),
        }
        cx.notify();
    }
    fn api_import_apply(&mut self, cx: &mut Context<Self>) {
        if let Some(report) = self.api.import.take() {
            let result = api::exchange::merge(&mut self.api.saved, &report, self.api.replace);
            if result.is_ok() {
                self.api.cancel();
                self.api.message = "导入完成，尚未发送任何请求".into();
                self.api.error = false;
                self.persist(cx);
            }
            self.api.result(result);
        }
        cx.notify();
    }
    fn api_file_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = dialogs::open_file("导入 API 文件", cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = (|| -> Result<()> {
                    let Some(path) = selected? else {
                        return Ok(());
                    };
                    let source = std::fs::read_to_string(path).context("读取 API 导入文件失败")?;
                    this.api
                        .source
                        .update(cx, |s, cx| s.set_value(source, window, cx));
                    this.api.page = Page::Import;
                    this.api_import_preview(cx);
                    Ok(())
                })();
                this.api.result(result);
                cx.notify();
            });
        })
        .detach();
    }
    fn api_download_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.api.busy {
            return;
        }
        let url = self.api.import_url.read(cx).value().to_string();
        let request = api::Request {
            url,
            method: "GET".into(),
            cookies: false,
            ..api::Request::default()
        };
        let settings = self.api.saved.settings.clone();
        let (sender, receiver) = oneshot::channel();
        self.api.busy = true;
        self.api.cancel = Arc::new(AtomicBool::new(false));
        let cancel = self.api.cancel.clone();
        let generation = self.api.generation;
        let spawned = std::thread::Builder::new()
            .name("devkit-api-import".into())
            .spawn(move || {
                let result = Session::default()
                    .execute(&request, &settings, &Evaluation::default(), &cancel)
                    .and_then(|r| {
                        ensure!(
                            (200..300).contains(&r.status),
                            "导入地址返回 HTTP {}",
                            r.status
                        );
                        Ok(r.text())
                    });
                let _ = sender.send(result);
            });
        if let Err(error) = spawned {
            self.api.busy = false;
            self.api.result(Err(error.into()));
            return;
        }
        cx.spawn_in(window, async move |view, cx| {
            let result = receiver.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.api.generation != generation {
                    return;
                }
                this.api.busy = false;
                match result {
                    Ok(Ok(source)) => {
                        this.api
                            .source
                            .update(cx, |s, cx| s.set_value(source, window, cx));
                        this.api_import_preview(cx);
                    }
                    Ok(Err(error)) => this.api.result(Err(error)),
                    Err(error) => this.api.result(Err(error.into())),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn api_save_bytes(
        &mut self,
        bytes: Vec<u8>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = dialogs::save_file(name, cx);
        cx.spawn_in(window, async move |view, cx| {
            let selected = prompt.await;
            let _ = view.update_in(cx, |this, _, cx| {
                let result = (|| -> Result<()> {
                    if let Some(path) = selected? {
                        use std::io::Write;
                        let mut temporary = tempfile::NamedTempFile::new_in(
                            path.parent().context("保存目录无效")?,
                        )?;
                        temporary.write_all(&bytes)?;
                        temporary.as_file().sync_all()?;
                        temporary.persist(path).map_err(|e| e.error)?;
                        this.api.message = "文件已保存".into();
                        this.api.error = false;
                    }
                    Ok(())
                })();
                this.api.result(result);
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
                        } else if let Some(r) = this
                            .api
                            .saved
                            .requests
                            .iter_mut()
                            .find(|r| r.id == request_id)
                        {
                            r.body.path = Some(path);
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
