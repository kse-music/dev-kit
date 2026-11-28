use super::*;
use anyhow::Context as _;
use devkit::database::{
    Cell, ConnectionConfig, ConnectionGroup, ConnectionProfile, DriverKind, ElasticsearchConfig,
    Execution, MongoConfig, RedisConfig, ResultSet, SavedDatabase, ServerConfig, Session,
};
use gpui_kit::component::table::{Column, DataTable, TableDelegate, TableEvent, TableState};

#[path = "database_browser.rs"]
mod browser;
#[cfg(test)]
#[path = "database_tests.rs"]
mod tests;

#[derive(Default)]
struct ResultGrid {
    data: ResultSet,
    row_marks: Vec<u8>,
    compact_json: bool,
}
impl ResultGrid {
    fn cell_preview(&self, row: usize, column: usize) -> String {
        let text = self.data.rows[row][column].text();
        if self.compact_json && text.contains(['\r', '\n']) {
            if let Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
                serde_json::from_str::<serde_json::Value>(&text)
            {
                return value.to_string();
            }
        }
        text
    }
}
impl TableDelegate for ResultGrid {
    fn columns_count(&self, _: &App) -> usize {
        self.data.columns.len()
    }
    fn rows_count(&self, _: &App) -> usize {
        self.data.rows.len()
    }
    fn column(&self, index: usize, _: &App) -> Column {
        Column::new(index.to_string(), self.data.columns[index].clone())
            .width(px(match self.data.columns[index].as_str() {
                "document" => 600.,
                "_source" => 480.,
                _ => 180.,
            }))
            .movable(false)
    }
    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let cell = &self.data.rows[row][column];
        let palette = Palette::new(cx.global::<Theme>().mode.is_dark());
        div()
            .w_full()
            .bg(match self.row_marks.get(row).copied().unwrap_or(0) {
                1 => rgba(0x26784855).into(),
                2 => rgba(0xa4772055).into(),
                3 => rgba(0xa83a3a66).into(),
                _ => gpui_kit::Hsla::transparent_black(),
            })
            .text_ellipsis()
            .text_size(px(12.))
            .text_color(if matches!(cell, Cell::Null) {
                palette.muted
            } else {
                palette.text
            })
            .child(self.cell_preview(row, column))
    }
    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        Some(self.data.rows[row][column].text().into())
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child("查询成功，结果集为空")
    }
}

struct DatabaseConnection {
    profile: ConnectionProfile,
    password: String,
    editor: Entity<EditorState>,
    grid: Entity<TableState<ResultGrid>>,
    session: Option<Session>,
    connected: bool,
    busy: bool,
    cancel_pending: bool,
    generation: u64,
    description: String,
    execution: Execution,
    selected_result: Option<usize>,
    message: String,
    error: bool,
    browse: browser::ConnectionBrowser,
    _subscriptions: Vec<Subscription>,
}
impl DatabaseConnection {
    fn new(profile: ConnectionProfile, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(profile.config.kind().language())
                .default_value(profile.command.clone())
        });
        let id = profile.id.clone();
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    if let Some(connection) = this
                        .database
                        .connections
                        .iter_mut()
                        .find(|connection| connection.profile.id == id)
                    {
                        connection.profile.command = connection.editor.read(cx).value().to_string();
                        this.schedule_save(window, cx);
                    }
                }
            },
        );
        let grid =
            cx.new(|cx| TableState::new(ResultGrid::default(), window, cx).cell_selectable(true));
        let selection = cx.subscribe(&grid, |_, _, _: &TableEvent, cx| cx.notify());
        Self {
            profile,
            password: String::new(),
            editor,
            grid,
            session: None,
            connected: false,
            busy: false,
            cancel_pending: false,
            generation: 0,
            description: String::new(),
            execution: Execution::default(),
            selected_result: None,
            message: "尚未连接".into(),
            error: false,
            browse: browser::ConnectionBrowser::default(),
            _subscriptions: vec![subscription, selection],
        }
    }
    fn working(&self) -> bool {
        self.busy || self.cancel_pending || self.browse.working()
    }
}
pub(super) struct DatabaseState {
    connections: Vec<DatabaseConnection>,
    active: Option<String>,
    form: Option<ConnectionForm>,
    groups: Vec<ConnectionGroup>,
    active_group: Option<String>,
    group_editor: Option<browser::GroupEditor>,
    group_focus: FocusHandle,
    tree_scroll: ScrollHandle,
    group_delete_prompt: bool,
}
impl DatabaseState {
    pub(super) fn new(
        saved: SavedDatabase,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let groups = saved.groups;
        let connections: Vec<_> = saved
            .connections
            .into_iter()
            .map(|mut profile| {
                if profile
                    .group
                    .as_ref()
                    .is_some_and(|id| !groups.iter().any(|group| &group.id == id))
                {
                    profile.group = None;
                }
                DatabaseConnection::new(profile, window, cx)
            })
            .collect();
        let active = saved
            .active_connection
            .filter(|id| {
                connections
                    .iter()
                    .any(|connection| &connection.profile.id == id)
            })
            .or_else(|| {
                connections
                    .first()
                    .map(|connection| connection.profile.id.clone())
            });
        let active_group = active
            .as_ref()
            .and_then(|id| {
                connections
                    .iter()
                    .find(|connection| &connection.profile.id == id)
            })
            .and_then(|connection| connection.profile.group.clone());
        Self {
            connections,
            active,
            form: None,
            groups,
            active_group,
            group_editor: None,
            group_focus: cx.focus_handle(),
            tree_scroll: ScrollHandle::new(),
            group_delete_prompt: false,
        }
    }
    pub(super) fn snapshot(&self) -> SavedDatabase {
        SavedDatabase {
            connections: self
                .connections
                .iter()
                .map(|connection| connection.profile.clone())
                .collect(),
            active_connection: self.active.clone(),
            groups: self.groups.clone(),
        }
    }
    fn index(&self) -> Option<usize> {
        self.active.as_ref().and_then(|id| {
            self.connections
                .iter()
                .position(|connection| &connection.profile.id == id)
        })
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.form {
            form.name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(index) = self.index() {
            if self.connections[index].browse.focus(window, cx) {
                return;
            }
            self.connections[index]
                .editor
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
    }
    pub(super) fn form_open(&self) -> bool {
        self.form.is_some()
    }
    pub(super) fn close_form(&mut self) {
        self.form = None;
    }
    pub(super) fn cancel_group_edit(&mut self, window: &mut Window, cx: &mut App) -> bool {
        if self.group_editor.take().is_none() {
            return false;
        }
        if self.active_group.is_some() {
            self.group_focus.focus(window, cx);
        } else {
            self.focus(window, cx);
        }
        true
    }
    #[cfg(test)]
    pub(super) fn working(&self) -> bool {
        self.connections.iter().any(DatabaseConnection::working)
            || self.form.as_ref().is_some_and(|form| form.testing)
    }
}
struct ConnectionForm {
    id: u64,
    editing: Option<String>,
    name: Entity<InputState>,
    kind: Entity<ChoiceState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    database: Entity<InputState>,
    auth_database: Entity<InputState>,
    previous_kind: DriverKind,
    tls: Entity<ChoiceState>,
    message: String,
    error: bool,
    testing: bool,
    _subscription: Subscription,
}
impl ConnectionForm {
    fn driver(&self, cx: &App) -> DriverKind {
        let selected = self.kind.read(cx).selected_value();
        DriverKind::ALL
            .into_iter()
            .find(|kind| selected.is_some_and(|value| value.as_ref() == kind.name()))
            .unwrap_or_default()
    }
    fn values(&self, cx: &App) -> anyhow::Result<(ConnectionProfile, String)> {
        let kind = self.driver(cx);
        let host = self.host.read(cx).value().trim().to_string();
        let server = ServerConfig {
            host: host.clone(),
            port: self
                .port
                .read(cx)
                .value()
                .parse::<u16>()
                .context("端口必须在 1–65535 之间")?,
            user: self.user.read(cx).value().trim().into(),
            database: self.database.read(cx).value().trim().into(),
            tls: self
                .tls
                .read(cx)
                .selected_value()
                .is_some_and(|value| value.as_ref() != "关闭"),
        };
        let config = match kind {
            DriverKind::Mysql => ConnectionConfig::Mysql(server),
            DriverKind::Postgres => ConnectionConfig::Postgres(server),
            DriverKind::Mongodb => ConnectionConfig::Mongodb(MongoConfig {
                host: server.host,
                port: server.port,
                user: server.user,
                database: server.database,
                auth_database: self.auth_database.read(cx).value().trim().into(),
                tls: server.tls,
            }),
            DriverKind::Redis => ConnectionConfig::Redis(RedisConfig {
                host: server.host,
                port: server.port,
                user: server.user,
                database: server
                    .database
                    .parse::<u32>()
                    .context("Redis 数据库编号必须是非负整数")?,
                tls: server.tls,
            }),
            DriverKind::Elasticsearch => ConnectionConfig::Elasticsearch(ElasticsearchConfig {
                host: server.host,
                port: server.port,
                user: server.user,
                tls: server.tls,
            }),
        };
        config.validate()?;
        anyhow::ensure!(
            !matches!(kind, DriverKind::Mongodb | DriverKind::Elasticsearch)
                || !config.endpoint().2.is_empty()
                || self.password.read(cx).value().is_empty(),
            "使用密码认证时请填写用户名"
        );
        let name = self.name.read(cx).value().trim().to_string();
        Ok((
            ConnectionProfile {
                id: self
                    .editing
                    .clone()
                    .unwrap_or_else(|| format!("connection-{:016x}", rand::random::<u64>())),
                name: if name.is_empty() {
                    format!("{host}:{}", config.endpoint().1)
                } else {
                    name
                },
                config,
                command: String::new(),
                group: None,
            },
            self.password.read(cx).value().to_string(),
        ))
    }
}

impl Workbench {
    pub(super) fn open_database_form(
        &mut self,
        editing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.group_editor = None;
        let connection = editing
            .then(|| self.database.index())
            .flatten()
            .map(|index| &self.database.connections[index]);
        if connection.is_some_and(|connection| connection.working() || connection.browse.pending())
        {
            return;
        }
        let kind = connection
            .map(|connection| connection.profile.config.kind())
            .unwrap_or_default();
        let server = connection
            .map(|connection| {
                let config = &connection.profile.config;
                let (host, port, user, tls) = config.endpoint();
                ServerConfig {
                    host: host.into(),
                    port,
                    user: user.into(),
                    database: config.database(),
                    tls,
                }
            })
            .unwrap_or_else(|| ServerConfig {
                host: "127.0.0.1".into(),
                port: kind.port(),
                user: kind.default_user().into(),
                database: kind.default_database().into(),
                tls: false,
            });
        let name_value = connection
            .map(|connection| connection.profile.name.clone())
            .unwrap_or_default();
        let password_value = connection
            .map(|connection| connection.password.clone())
            .unwrap_or_default();
        let editing = connection.map(|connection| connection.profile.id.clone());
        let auth_value = match connection.map(|connection| &connection.profile.config) {
            Some(ConnectionConfig::Mongodb(config)) => config.auth_database.clone(),
            _ => "admin".into(),
        };
        let input = |value: String,
                     placeholder: &'static str,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(value)
                    .placeholder(placeholder)
            })
        };
        let name = input(name_value, "例如：本地开发库", window, cx);
        let host = input(server.host, "主机或 IP 地址", window, cx);
        let port = input(server.port.to_string(), "端口", window, cx);
        let user = input(server.user, "用户名", window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(password_value)
                .placeholder("密码仅保留在当前会话")
                .masked(true)
        });
        let database = input(
            server.database,
            if kind == DriverKind::Redis {
                "0"
            } else {
                "数据库名"
            },
            window,
            cx,
        );
        let auth_database = input(auth_value, "admin", window, cx);
        let initial_kind = kind;
        let kind = cx.new(|cx| {
            SelectState::new(
                DriverKind::ALL
                    .into_iter()
                    .map(|kind| kind.name().into())
                    .collect::<Vec<SharedString>>(),
                Some(IndexPath::new(
                    DriverKind::ALL
                        .iter()
                        .position(|value| *value == kind)
                        .unwrap(),
                )),
                window,
                cx,
            )
        });
        let tls = cx.new(|cx| {
            SelectState::new(
                vec!["关闭".into(), "TLS（验证证书）".into()],
                Some(IndexPath::new(usize::from(server.tls))),
                window,
                cx,
            )
        });
        let subscription = cx.subscribe_in(
            &kind,
            window,
            |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                if let Some(form) = &mut this.database.form {
                    let kind = form.driver(cx);
                    let previous = form.previous_kind;
                    if kind == previous {
                        return;
                    }
                    let current_port = form.port.read(cx).value();
                    if current_port == previous.port().to_string() {
                        form.port.update(cx, |state, cx| {
                            state.set_value(kind.port().to_string(), window, cx)
                        });
                    }
                    let current_user = form.user.read(cx).value();
                    if current_user == previous.default_user() {
                        form.user.update(cx, |state, cx| {
                            state.set_value(kind.default_user(), window, cx)
                        });
                    }
                    form.database.update(cx, |state, cx| {
                        state.set_value(kind.default_database(), window, cx);
                        state.set_placeholder(
                            if kind == DriverKind::Redis {
                                "0"
                            } else {
                                "数据库名"
                            },
                            window,
                            cx,
                        );
                    });
                    form.previous_kind = kind;
                    form.message.clear();
                    form.error = false;
                    cx.notify();
                }
            },
        );
        self.database.form = Some(ConnectionForm {
            id: rand::random(),
            editing,
            name,
            kind,
            host,
            port,
            user,
            password,
            database,
            auth_database,
            previous_kind: initial_kind,
            tls,
            message: String::new(),
            error: false,
            testing: false,
            _subscription: subscription,
        });
        self.database.focus(window, cx);
        cx.notify();
    }
    fn save_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing {
            return;
        }
        let (mut profile, password) = match form.values(cx) {
            Ok(values) => values,
            Err(error) => {
                form.message = format!("{error:#}");
                form.error = true;
                cx.notify();
                return;
            }
        };
        let id = profile.id.clone();
        if let Some(connection) = self
            .database
            .connections
            .iter_mut()
            .find(|connection| connection.profile.id == id)
        {
            if connection.working() {
                return;
            }
            profile.group = connection.profile.group.clone();
            if profile.config.kind() != connection.profile.config.kind() {
                let replacement = DatabaseConnection::new(profile, window, cx);
                *connection = replacement;
            } else {
                profile.command = connection.profile.command.clone();
                connection.profile = profile;
            }
            connection.password = password;
            connection.session = None;
            connection.connected = false;
            connection.generation += 1;
            connection.browse = browser::ConnectionBrowser::default();
        } else {
            profile.group = self.database.active_group.clone();
            if let Some(group) = self
                .database
                .groups
                .iter_mut()
                .find(|group| Some(&group.id) == profile.group.as_ref())
            {
                group.collapsed = false;
            }
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = password;
            self.database.connections.push(connection);
        }
        self.database.active = Some(id);
        self.database.form = None;
        self.persist(cx);
        self.connect_database(window, cx);
    }
    fn test_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing {
            return;
        }
        let (profile, password) = match form.values(cx) {
            Ok(values) => values,
            Err(error) => {
                form.message = format!("{error:#}");
                form.error = true;
                cx.notify();
                return;
            }
        };
        let (session, response) = match Session::connect(profile.config, password) {
            Ok(value) => value,
            Err(error) => {
                form.message = format!("{error:#}");
                form.error = true;
                cx.notify();
                return;
            }
        };
        let id = form.id;
        form.testing = true;
        form.message = "正在测试连接…".into();
        form.error = false;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("连接测试线程意外退出")
                .and_then(|result| result);
            drop(session);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(form) = &mut this.database.form {
                    if form.id != id {
                        return;
                    }
                    form.testing = false;
                    form.error = result.is_err();
                    form.message = match result {
                        Ok(description) => format!("连接成功 · {description}"),
                        Err(error) => format!("{error:#}"),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn connect_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.working() || connection.connected {
            return;
        }
        let (session, response) = match Session::connect(
            connection.profile.config.clone(),
            connection.password.clone(),
        ) {
            Ok(value) => value,
            Err(error) => {
                connection.message = format!("{error:#}");
                connection.error = true;
                cx.notify();
                return;
            }
        };
        connection.generation += 1;
        let generation = connection.generation;
        let id = connection.profile.id.clone();
        connection.session = Some(session);
        connection.busy = true;
        connection.message = "正在连接…".into();
        connection.error = false;
        connection.execution = Execution::default();
        connection.selected_result = None;
        connection.grid.update(cx, |grid, cx| {
            grid.delegate_mut().data = ResultSet::default();
            grid.refresh(cx);
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("数据库后台线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                connection.busy = false;
                connection.error = result.is_err();
                match result {
                    Ok(description) => {
                        connection.connected = true;
                        connection.description = description.clone();
                        connection.message = format!("已连接 · {description}");
                    }
                    Err(error) => {
                        connection.connected = false;
                        connection.session = None;
                        connection.description.clear();
                        connection.message = format!("{error:#}");
                    }
                }
                if connection.connected {
                    this.start_database_browser(&id, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn run_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.database.form_open() || self.database.group_editor.is_some() {
            return;
        }
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.busy || connection.cancel_pending || connection.browse.has_active_table() {
            return;
        }
        let Some(session) = &connection.session else {
            return;
        };
        if !connection.connected {
            return;
        }
        connection.profile.command = connection.editor.read(cx).value().to_string();
        let response = match session.execute(connection.profile.command.clone()) {
            Ok(response) => response,
            Err(error) => {
                connection.message = format!("{error:#}");
                connection.error = true;
                cx.notify();
                return;
            }
        };
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        connection.busy = true;
        connection.message = "正在执行…".into();
        connection.error = false;
        connection.execution = Execution::default();
        connection.selected_result = None;
        cx.spawn_in(window, async move |view, cx| {
            let result = response.await;
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                connection.busy = false;
                let cancellation_error = connection.error.then(|| connection.message.clone());
                connection.execution = result.unwrap_or_else(|_| Execution {
                    error: Some("数据库后台线程意外退出，请重新连接".into()),
                    disconnected: true,
                    ..Default::default()
                });
                if connection.execution.disconnected {
                    connection.connected = false;
                    connection.session = None;
                }
                connection.error = connection.execution.error.is_some();
                let elapsed = connection.execution.elapsed.as_millis();
                connection.message = if connection.execution.cancelled {
                    format!(
                        "已请求取消查询 · {elapsed} ms{}",
                        connection
                            .execution
                            .error
                            .as_ref()
                            .map(|error| format!(" · {error}"))
                            .unwrap_or_default()
                    )
                } else if let Some(error) = &connection.execution.error {
                    format!("执行失败 · {elapsed} ms · {error}")
                } else {
                    format!("执行完成 · {elapsed} ms")
                };
                if let Some(error) = cancellation_error {
                    connection.error = true;
                    connection
                        .message
                        .push_str(&format!(" · 取消请求失败：{error}"));
                }
                connection.selected_result = connection.execution.results.len().checked_sub(1);
                let result = connection
                    .selected_result
                    .map(|index| connection.execution.results[index].clone())
                    .unwrap_or_default();
                connection.grid.update(cx, |grid, cx| {
                    grid.delegate_mut().data = result;
                    grid.refresh(cx);
                });
                cx.notify();
            });
        })
        .detach();
        self.persist(cx);
        cx.notify();
    }
    fn cancel_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.busy || !connection.connected || connection.cancel_pending {
            return;
        }
        let Some(session) = &connection.session else {
            return;
        };
        let response = match session.cancel() {
            Ok(response) => response,
            Err(error) => {
                connection.message = format!("{error:#}");
                connection.error = true;
                cx.notify();
                return;
            }
        };
        connection.cancel_pending = true;
        connection.message = "正在请求取消查询…".into();
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("查询取消线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) {
                    connection.cancel_pending = false;
                    if let Err(error) = result {
                        connection.error = true;
                        connection.message = format!("取消失败：{error:#}");
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn disconnect_database(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.working() || connection.browse.pending() {
            return;
        }
        connection.session = None;
        connection.connected = false;
        connection.generation += 1;
        connection.description.clear();
        connection.message = "已断开连接".into();
        connection.error = false;
        connection.browse = browser::ConnectionBrowser::default();
        cx.notify();
    }
    fn remove_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
            return;
        };
        if self.database.connections[index].working()
            || self.database.connections[index].browse.pending()
        {
            return;
        }
        self.database.connections.remove(index);
        self.database.active = self
            .database
            .connections
            .first()
            .map(|connection| connection.profile.id.clone());
        self.database.focus(window, cx);
        self.persist(cx);
        cx.notify();
    }
    pub(super) fn database_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        self.database_tree(cx)
    }
    pub(super) fn database_center(&self, cx: &mut Context<Self>) -> AnyElement {
        if self
            .database
            .index()
            .is_some_and(|index| self.database.connections[index].browse.has_active_table())
        {
            return self.database_table_center(cx);
        }
        self.database_query_center(cx)
    }
    fn database_query_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let body = div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.panel);
        let Some(index) = self.database.index() else {
            return body.into_any_element();
        };
        let connection = &self.database.connections[index];
        let config = &connection.profile.config;
        let (host, port, _, _) = config.endpoint();
        let database = config.database();
        let endpoint = format!(
            "{}:{}{}",
            host,
            port,
            if database.is_empty() {
                String::new()
            } else {
                format!(" / {database}")
            }
        );
        let mut results = div().size_full().min_h_0().flex().flex_col();
        let tabs = div()
            .id("database-result-tabs")
            .flex()
            .flex_none()
            .overflow_x_scroll()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(palette.border)
            .children(connection.execution.results.iter().enumerate().map(
                |(result_index, result)| {
                    Button::new(("database-result", result_index))
                        .small()
                        .ghost()
                        .when(connection.selected_result == Some(result_index), |button| {
                            button.primary()
                        })
                        .label(format!(
                            "结果 {} · {}",
                            result_index + 1,
                            if result.columns.is_empty() {
                                format!("影响 {} 行", result.affected_rows.unwrap_or(0))
                            } else {
                                format!("{} 行", result.row_count)
                            }
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(index) = this.database.index() {
                                let connection = &mut this.database.connections[index];
                                connection.selected_result = Some(result_index);
                                let data = connection.execution.results[result_index].clone();
                                connection.grid.update(cx, |grid, cx| {
                                    grid.delegate_mut().data = data;
                                    grid.refresh(cx);
                                });
                                cx.notify();
                            }
                        }))
                        .into_any_element()
                },
            ));
        results = results.child(tabs);
        if let Some(result) = connection
            .selected_result
            .map(|index| &connection.execution.results[index])
        {
            let status = if result.columns.is_empty() {
                format!(
                    "影响 {} 行{}",
                    result.affected_rows.unwrap_or(0),
                    result
                        .last_insert_id
                        .map(|id| format!(" · 插入 ID {id}"))
                        .unwrap_or_default()
                )
            } else if result.truncated() {
                format!(
                    "已读取 {} 行 · 仅展示和复制前 {} 行，请缩小查询范围或设置 limit",
                    result.row_count,
                    result.rows.len()
                )
            } else {
                format!("{} 行 · {} 列", result.row_count, result.columns.len())
            };
            results = results.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.))
                            .text_color(palette.muted)
                            .child(status),
                    )
                    .child(
                        Button::new("database-copy-cell")
                            .label("复制单元格")
                            .small()
                            .disabled(connection.grid.read(cx).selected_cell().is_none())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let grid = this.database.connections[index].grid.read(cx);
                                    if let Some((row, column)) = grid.selected_cell() {
                                        if let Some(cell) = grid
                                            .delegate()
                                            .data
                                            .rows
                                            .get(row)
                                            .and_then(|row| row.get(column))
                                        {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                cell.text(),
                                            ));
                                        }
                                    }
                                }
                            })),
                    )
                    .child(
                        Button::new("database-copy-result")
                            .label("复制结果")
                            .small()
                            .disabled(result.columns.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let connection = &this.database.connections[index];
                                    if let Some(result) = connection
                                        .selected_result
                                        .map(|index| &connection.execution.results[index])
                                    {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            result.tsv(),
                                        ));
                                    }
                                }
                            })),
                    ),
            );
            if result.columns.is_empty() {
                results = results.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(palette.muted)
                        .child("语句执行成功"),
                );
            } else {
                results = results.child(
                    div().flex_1().min_h_0().child(
                        DataTable::new(&connection.grid)
                            .stripe(true)
                            .small()
                            .accessibility_label("SQL 查询结果"),
                    ),
                );
            }
        } else {
            results = results.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(palette.muted)
                    .child(if connection.busy {
                        "等待查询返回…"
                    } else {
                        "暂无结果集"
                    }),
            );
        }
        body.child(self.database_pages(cx))
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_3()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .child(connection.profile.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child(endpoint),
                            ),
                    )
                    .child(Self::badge(
                        if connection.connected {
                            "已连接"
                        } else {
                            "未连接"
                        },
                        palette,
                    ))
                    .child(
                        Button::new("database-edit")
                            .label("编辑连接")
                            .small()
                            .disabled(connection.working() || connection.browse.pending())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_database_form(true, window, cx)
                            })),
                    )
                    .child(
                        Button::new("database-remove")
                            .label("移除")
                            .small()
                            .ghost()
                            .disabled(connection.working() || connection.browse.pending())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.remove_database(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        Button::new("database-connect")
                            .label("连接")
                            .small()
                            .disabled(connection.working() || connection.connected)
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.connect_database(window, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("database-disconnect")
                            .label("断开")
                            .small()
                            .disabled(
                                connection.working()
                                    || connection.browse.pending()
                                    || !connection.connected,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.disconnect_database(cx))),
                    )
                    .child(
                        Button::new("database-execute")
                            .label(if config.kind().language() == "sql" {
                                "执行 SQL　Ctrl Enter"
                            } else {
                                "执行命令　Ctrl Enter"
                            })
                            .primary()
                            .small()
                            .disabled(connection.working() || !connection.connected)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.run_database(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("database-cancel")
                            .label("取消查询")
                            .small()
                            .disabled(
                                !connection.busy
                                    || !connection.connected
                                    || connection.cancel_pending,
                            )
                            .on_click(
                                cx.listener(|this, _, window, cx| this.cancel_database(window, cx)),
                            ),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(palette.muted)
                            .child(config.kind().command_hint()),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    v_resizable(("database-editor-results", index))
                        .child(
                            resizable_panel().size(px(300.)).child(
                                div()
                                    .size_full()
                                    .child(Editor::new(&connection.editor).bordered(false)),
                            ),
                        )
                        .child(resizable_panel().child(results)),
                ),
            )
            .child(
                div()
                    .id("database-status")
                    .min_h(px(32.))
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .flex_none()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(palette.border)
                    .text_size(px(12.))
                    .text_color(if connection.error {
                        rgb(0xe58b98).into()
                    } else {
                        palette.muted
                    })
                    .child(connection.message.clone()),
            )
            .into_any_element()
    }
    pub(super) fn database_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let form = self.database.form.as_ref().expect("connection form open");
        let kind = form.driver(cx);
        let field = |label: &'static str, id: &'static str, input: &Entity<InputState>| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(palette.muted)
                        .child(label),
                )
                .child(
                    div()
                        .id(id)
                        .test_support()
                        .child(Input::new(input).disabled(form.testing)),
                )
        };
        div()
            .absolute()
            .inset_0()
            .bg(hsla(0., 0., 0., 0.45))
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .child(
                div()
                    .id("database-connection-form")
                    .test_support()
                    .w(px(640.))
                    .max_w_full()
                    .max_h_full()
                    .overflow_hidden()
                    .rounded_lg()
                    .bg(palette.panel)
                    .border_1()
                    .border_color(palette.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .px_6()
                            .pt_5()
                            .pb_4()
                            .border_b_1()
                            .border_color(palette.border)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_size(px(20.)).child(if form.editing.is_some() {
                                "编辑数据库连接"
                            } else {
                                "新建数据库连接"
                            }))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.muted)
                                    .child("配置连接信息，测试成功后即可开始使用。"),
                            ),
                    )
                    .child(
                        div()
                            .id("database-form-body")
                            .min_h_0()
                            .max_h(px(460.))
                            .overflow_y_scroll()
                            .px_6()
                            .py_4()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .flex()
                                    .gap_4()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(palette.muted)
                                                    .child("数据库类型"),
                                            )
                                            .child(Select::new(&form.kind).disabled(form.testing)),
                                    )
                                    .child(field("连接名称", "database-form-name", &form.name)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("连接地址"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_4()
                                    .child(field("主机", "database-form-host", &form.host))
                                    .child(div().w(px(112.)).flex_none().child(field(
                                        "端口",
                                        "database-form-port",
                                        &form.port,
                                    ))),
                            )
                            .when(kind != DriverKind::Elasticsearch, |body| {
                                body.child(
                                    div()
                                        .flex()
                                        .gap_4()
                                        .child(field(
                                            if kind == DriverKind::Redis {
                                                "数据库编号"
                                            } else {
                                                "数据库"
                                            },
                                            "database-form-database",
                                            &form.database,
                                        ))
                                        .when(kind == DriverKind::Mongodb, |row| {
                                            row.child(field(
                                                "认证数据库",
                                                "database-form-auth-database",
                                                &form.auth_database,
                                            ))
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                    .child("身份认证"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_4()
                                    .child(field("用户名", "database-form-user", &form.user))
                                    .child(field("密码", "database-form-password", &form.password)),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(palette.muted)
                                    .child("传输加密"),
                            )
                            .child(Select::new(&form.tls).disabled(form.testing))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .child("密码仅在当前会话使用，重启后需重新输入。"),
                            ),
                    )
                    .when(!form.message.is_empty(), |el| {
                        el.child(
                            div()
                                .max_h(px(72.))
                                .flex_none()
                                .mx_6()
                                .mb_3()
                                .id("database-form-message")
                                .overflow_y_scroll()
                                .text_size(px(12.))
                                .text_color(if form.error {
                                    rgb(0xe58b98).into()
                                } else {
                                    palette.accent
                                })
                                .child(form.message.clone()),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px_6()
                            .py_4()
                            .border_t_1()
                            .border_color(palette.border)
                            .child(
                                Button::new("database-test")
                                    .label(if form.testing {
                                        "测试连接中…"
                                    } else {
                                        "测试连接"
                                    })
                                    .disabled(form.testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.test_database_form(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(Button::new("database-form-cancel").label("取消").on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.database.close_form();
                                    this.focus_current(window, cx);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("database-form-save")
                                    .label("保存并连接")
                                    .primary()
                                    .disabled(form.testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_database_form(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
