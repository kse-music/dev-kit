use super::*;
use anyhow::Context as _;
use devkit::database::{
    Cell, ConnectionConfig, ConnectionGroup, ConnectionProfile, DriverKind, ElasticsearchConfig,
    Execution, MongoConfig, ProtectedPassword, RedisConfig, RedisTopology, ResultSet,
    SavedDatabase, ServerConfig, Session, SqlDraft, SqliteConfig,
};
use gpui_kit::component::menu::ContextMenuExt;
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
    mysql_menu: Option<(WeakEntity<Workbench>, u64)>,
    redis_menu: Option<(WeakEntity<Workbench>, u64)>,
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
        let content = div()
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
            .child(self.cell_preview(row, column));
        if let Some((view, token)) = &self.mysql_menu {
            let view = view.clone();
            let token = *token;
            content
                .id(("mysql-grid-cell", row * self.data.columns.len() + column))
                .test_support()
                .context_menu(move |menu, window, cx| {
                    Workbench::mysql_grid_menu(&view, token, row, column, menu, window, cx)
                })
                .into_any_element()
        } else if let Some((view, token)) = &self.redis_menu {
            let view = view.clone();
            let token = *token;
            content
                .id(("redis-grid-cell", row * self.data.columns.len() + column))
                .test_support()
                .context_menu(move |menu, _, cx| {
                    Workbench::redis_grid_menu(&view, token, row, menu, cx)
                })
                .into_any_element()
        } else {
            content.into_any_element()
        }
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
    protected_password: Option<ProtectedPassword>,
    main: CommandPane,
    generation: u64,
    description: String,
    browse: browser::ConnectionBrowser,
    drafts: Vec<SqlDraft>,
    query_tabs: BTreeMap<usize, CommandPane>,
}
struct CommandPane {
    editor: Entity<EditorState>,
    grid: Entity<TableState<ResultGrid>>,
    session: Option<Session>,
    connected: bool,
    busy: bool,
    cancel_pending: bool,
    execution: Execution,
    selected_result: Option<usize>,
    message: String,
    error: bool,
    _subscriptions: Vec<Subscription>,
}
impl CommandPane {
    fn new(
        id: String,
        query: Option<usize>,
        language: &'static str,
        command: String,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .default_value(command)
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            move |this, editor, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(index) = this.database.connection_index(&id)
                {
                    let connection = &mut this.database.connections[index];
                    let text = editor.read(cx).value().to_string();
                    match query {
                        Some(i) => connection.drafts[i].command = text,
                        None => connection.profile.command = text,
                    }
                    this.schedule_save(window, cx);
                }
            },
        );
        let grid =
            cx.new(|cx| TableState::new(ResultGrid::default(), window, cx).cell_selectable(true));
        let selection = cx.subscribe(&grid, |_, _, _: &TableEvent, cx| cx.notify());
        Self {
            editor,
            grid,
            session: None,
            connected: false,
            busy: false,
            cancel_pending: false,
            execution: Execution::default(),
            selected_result: None,
            message: "尚未连接".into(),
            error: false,
            _subscriptions: vec![subscription, selection],
        }
    }
    fn working(&self) -> bool {
        self.busy || self.cancel_pending
    }
}
impl DatabaseConnection {
    fn new(profile: ConnectionProfile, window: &mut Window, cx: &mut Context<Workbench>) -> Self {
        let main = CommandPane::new(
            profile.id.clone(),
            None,
            profile.config.kind().language(),
            profile.command.clone(),
            window,
            cx,
        );
        Self {
            profile,
            password: String::new(),
            protected_password: None,
            main,
            generation: 0,
            description: String::new(),
            browse: Default::default(),
            drafts: vec![],
            query_tabs: BTreeMap::new(),
        }
    }
    fn saved_password(&self) -> anyhow::Result<String> {
        match &self.protected_password {
            Some(protected) => protected.open(&self.profile),
            None => Ok(self.password.clone()),
        }
    }
    fn pane(&self, query: Option<usize>) -> Option<&CommandPane> {
        match query {
            Some(i) => self.query_tabs.get(&i),
            None => Some(&self.main),
        }
    }
    fn pane_mut(&mut self, query: Option<usize>) -> Option<&mut CommandPane> {
        match query {
            Some(i) => self.query_tabs.get_mut(&i),
            None => Some(&mut self.main),
        }
    }
    fn working(&self) -> bool {
        self.main.working()
            || self.query_tabs.values().any(CommandPane::working)
            || self.browse.working()
    }
    fn can_manage(&self, cx: &App) -> bool {
        !self.working() && !self.browse.pending(cx)
    }
}
pub(super) struct DatabaseState {
    connections: Vec<DatabaseConnection>,
    active: Option<String>,
    form: Option<ConnectionForm>,
    groups: Vec<ConnectionGroup>,
    selected_group: Option<String>,
    objects_focus: FocusHandle,
    tree_focus: FocusHandle,
    group_editor: Option<browser::GroupEditor>,
    group_focus: FocusHandle,
    tree_scroll: ScrollHandle,
    group_delete_prompt: bool,
    table_change_prompt: bool,
}
impl DatabaseState {
    pub(super) fn new(
        mut saved: SavedDatabase,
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
                let drafts = saved.queries.remove(&profile.id).unwrap_or_default();
                let protected_password = saved.protected_passwords.remove(&profile.id);
                let mut connection = DatabaseConnection::new(profile, window, cx);
                connection.protected_password = protected_password;
                connection.drafts = drafts;
                connection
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
        Self {
            connections,
            active,
            form: None,
            groups,
            selected_group: None,
            objects_focus: cx.focus_handle(),
            tree_focus: cx.focus_handle(),
            group_editor: None,
            group_focus: cx.focus_handle(),
            tree_scroll: ScrollHandle::new(),
            group_delete_prompt: false,
            table_change_prompt: false,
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
            protected_passwords: self
                .connections
                .iter()
                .filter_map(|connection| {
                    Some((
                        connection.profile.id.clone(),
                        connection.protected_password.clone()?,
                    ))
                })
                .collect(),
            queries: self
                .connections
                .iter()
                .filter(|c| !c.drafts.is_empty())
                .map(|c| (c.profile.id.clone(), c.drafts.clone()))
                .collect(),
        }
    }
    fn index(&self) -> Option<usize> {
        self.connection_index(self.active.as_deref()?)
    }
    fn connection_index(&self, id: &str) -> Option<usize> {
        self.connections
            .iter()
            .position(|connection| connection.profile.id == id)
    }
    fn select_connection(&mut self, id: &str) -> Option<usize> {
        let index = self.connection_index(id)?;
        self.active = Some(id.to_owned());
        self.selected_group = None;
        self.connections[index].browse.clear_selection();
        Some(index)
    }
    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(form) = &self.form {
            form.name.read(cx).focus_handle(cx).focus(window, cx);
        } else if let Some(index) = self.index() {
            if self.connections[index].browse.focus(window, cx) {
                return;
            }
            let connection = &self.connections[index];
            if let browser::DatabasePage::Query(query) = connection.browse.page
                && let Some(pane) = connection.pane(query)
            {
                pane.editor.read(cx).focus_handle(cx).focus(window, cx);
            } else {
                self.objects_focus.focus(window, cx);
            }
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
        if self.selected_group.is_some() {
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
    group: Option<String>,
    name: Entity<InputState>,
    kind: Entity<ChoiceState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    user: Entity<InputState>,
    password: Entity<InputState>,
    sqlite_path: Entity<InputState>,
    sqlite_read_only: bool,
    password_unreadable: bool,
    database: Entity<InputState>,
    auth_database: Entity<InputState>,
    redis_mode: Entity<ChoiceState>,
    redis_nodes: Entity<InputState>,
    sentinel_service: Entity<InputState>,
    sentinel_auth: Entity<ChoiceState>,
    saved_redis_database: u32,
    previous_kind: DriverKind,
    previous_default_port: u16,
    tls: bool,
    message: String,
    error: bool,
    testing: bool,
    _subscriptions: Vec<Subscription>,
}
impl ConnectionForm {
    fn redis_mode<'a>(&'a self, cx: &'a App) -> &'a str {
        self.redis_mode
            .read(cx)
            .selected_value()
            .map(|s| s.as_ref())
            .unwrap_or("单机")
    }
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
            port: if kind == DriverKind::Sqlite {
                0
            } else {
                self.port
                    .read(cx)
                    .value()
                    .parse::<u16>()
                    .context("端口必须在 1–65535 之间")?
            },
            user: self.user.read(cx).value().trim().into(),
            database: self.database.read(cx).value().trim().into(),
            tls: self.tls,
        };
        let config = match kind {
            DriverKind::Sqlite => ConnectionConfig::Sqlite(SqliteConfig {
                path: self.sqlite_path.read(cx).value().trim().into(),
                read_only: self.sqlite_read_only,
            }),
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
            DriverKind::Redis => {
                let nodes = || {
                    let text = self.redis_nodes.read(cx).value();
                    if text.trim().is_empty() {
                        Ok(Vec::new())
                    } else {
                        text.split([',', '，'])
                            .map(str::parse)
                            .collect::<anyhow::Result<Vec<_>>>()
                    }
                };
                let topology = match self.redis_mode(cx) {
                    "集群" => RedisTopology::Cluster { nodes: nodes()? },
                    "哨兵" => RedisTopology::Sentinel {
                        nodes: nodes()?,
                        service: self.sentinel_service.read(cx).value().trim().into(),
                        authenticate_sentinel: self
                            .sentinel_auth
                            .read(cx)
                            .selected_value()
                            .is_some_and(|s| s == "使用 Redis 凭据"),
                    },
                    _ => RedisTopology::Standalone,
                };
                ConnectionConfig::Redis(RedisConfig {
                    host: server.host,
                    port: server.port,
                    user: server.user,
                    database: if matches!(topology, RedisTopology::Standalone) {
                        self.saved_redis_database
                    } else {
                        0
                    },
                    topology,
                    tls: server.tls,
                })
            }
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
                    if let ConnectionConfig::Sqlite(s) = &config {
                        s.path
                            .file_stem()
                            .context("请选择数据库文件")?
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        format!("{host}:{}", config.endpoint().1)
                    }
                } else {
                    name
                },
                config,
                command: String::new(),
                group: self.group.clone(),
            },
            if kind == DriverKind::Sqlite {
                String::new()
            } else {
                self.password.read(cx).value().to_string()
            },
        ))
    }
}

impl Workbench {
    pub(super) fn open_database_form(
        &mut self,
        editing: Option<&str>,
        group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.database.group_editor = None;
        let connection = if let Some(id) = editing {
            let Some(index) = self.database.connection_index(id) else {
                return;
            };
            let connection = &self.database.connections[index];
            if !connection.can_manage(cx) {
                return;
            }
            Some(connection)
        } else {
            None
        };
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
        let (password_value, password_error) = match connection
            .map(DatabaseConnection::saved_password)
            .transpose()
        {
            Ok(value) => (value.unwrap_or_default(), None),
            Err(error) => (
                String::new(),
                Some(format!("{error:#}。请重新输入密码后保存。")),
            ),
        };
        let editing = connection.map(|connection| connection.profile.id.clone());
        let auth_value = match connection.map(|connection| &connection.profile.config) {
            Some(ConnectionConfig::Mongodb(config)) => config.auth_database.clone(),
            _ => "admin".into(),
        };
        let redis = connection.and_then(|c| match &c.profile.config {
            ConnectionConfig::Redis(config) => Some(config),
            _ => None,
        });
        let (mode_index, service, authenticate_sentinel) = match redis.map(|r| &r.topology) {
            Some(RedisTopology::Cluster { .. }) => (1, "", false),
            Some(RedisTopology::Sentinel {
                service,
                authenticate_sentinel,
                ..
            }) => (2, service.as_str(), *authenticate_sentinel),
            _ => (0, "", false),
        };
        let saved_redis_database = redis.map_or(0, |r| r.database);
        let nodes = redis
            .into_iter()
            .flat_map(|r| r.topology.nodes())
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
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
        let sqlite = connection.and_then(|c| match &c.profile.config {
            ConnectionConfig::Sqlite(s) => Some(s),
            _ => None,
        });
        let sqlite_path = input(
            sqlite
                .map(|s| s.path.to_string_lossy().into_owned())
                .unwrap_or_default(),
            "SQLite 数据库文件的完整路径",
            window,
            cx,
        );
        let sqlite_read_only = sqlite.is_none_or(|s| s.read_only);
        let name = input(name_value, "例如：本地开发库", window, cx);
        let host = input(server.host, "主机或 IP 地址", window, cx);
        let port = input(server.port.to_string(), "端口", window, cx);
        let user = input(server.user, "用户名", window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(password_value)
                .placeholder("连接密码")
                .masked(true)
        });
        let database = input(server.database, "数据库名", window, cx);
        let redis_nodes = input(nodes, "主机:端口，多个节点用逗号分隔", window, cx);
        let sentinel_service = input(service.into(), "例如：mymaster", window, cx);
        let redis_mode = cx.new(|cx| {
            SelectState::new(
                vec!["单机".into(), "集群".into(), "哨兵".into()],
                Some(IndexPath::new(mode_index)),
                window,
                cx,
            )
        });
        let sentinel_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "使用 Redis 凭据".into()],
                Some(IndexPath::new(usize::from(authenticate_sentinel))),
                window,
                cx,
            )
        });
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
        let subscriptions = [&kind, &redis_mode].map(|select| {
            cx.subscribe_in(
                select,
                window,
                |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                    if let Some(form) = &mut this.database.form {
                        let kind = form.driver(cx);
                        let previous = form.previous_kind;
                        let port = if kind == DriverKind::Redis && form.redis_mode(cx) == "哨兵" {
                            26379
                        } else {
                            kind.port()
                        };
                        let current_port = form.port.read(cx).value();
                        if current_port == form.previous_default_port.to_string() {
                            form.port.update(cx, |state, cx| {
                                state.set_value(port.to_string(), window, cx)
                            });
                        }
                        form.previous_default_port = port;
                        if previous != kind {
                            let current_user = form.user.read(cx).value();
                            if current_user == previous.default_user() {
                                form.user.update(cx, |state, cx| {
                                    state.set_value(kind.default_user(), window, cx)
                                });
                            }
                            form.database.update(cx, |state, cx| {
                                state.set_value(kind.default_database(), window, cx);
                            });
                            form.previous_kind = kind;
                        }
                        form.message.clear();
                        form.error = false;
                        cx.notify();
                    }
                },
            )
        });
        self.database.form = Some(ConnectionForm {
            id: rand::random(),
            editing,
            group,
            name,
            kind,
            host,
            port,
            user,
            password,
            sqlite_path,
            sqlite_read_only,
            password_unreadable: password_error.is_some(),
            database,
            auth_database,
            redis_mode,
            redis_nodes,
            sentinel_service,
            sentinel_auth,
            saved_redis_database,
            previous_kind: initial_kind,
            previous_default_port: if mode_index == 2 {
                26379
            } else {
                initial_kind.port()
            },
            tls: server.tls,
            error: password_error.is_some(),
            message: password_error.unwrap_or_default(),
            testing: false,
            _subscriptions: subscriptions.into(),
        });
        self.database.focus(window, cx);
        cx.notify();
    }
    fn pick_sqlite_file(&mut self, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.database.form.as_ref().map(|f| f.id) else {
            return;
        };
        let prompt = if create {
            dialogs::save_file("database.sqlite3", cx)
        } else {
            dialogs::open_file("选择 SQLite 数据库文件", cx)
        };
        cx.spawn_in(window, async move |view, cx| {
            let result = match prompt.await {
                Ok(Some(path)) if create => {
                    cx.background_executor()
                        .spawn(async move {
                            SqliteConfig::create_file(&path)?;
                            Ok(Some(path))
                        })
                        .await
                }
                other => other,
            };
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(form) = this
                    .database
                    .form
                    .as_mut()
                    .filter(|f| f.id == id && f.driver(cx) == DriverKind::Sqlite)
                else {
                    return;
                };
                match result {
                    Ok(Some(path)) => {
                        if create {
                            form.sqlite_read_only = false;
                        }
                        form.sqlite_path.update(cx, |s, cx| {
                            s.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                        form.message.clear();
                        form.error = false;
                    }
                    Ok(None) => return,
                    Err(error) => {
                        form.message = format!("{error:#}");
                        form.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_save_database_form(window, cx)
            && let Some(form) = &mut self.database.form
        {
            form.message = format!("{error:#}");
            form.error = true;
            cx.notify();
        }
    }
    fn try_save_database_form(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let Some(form) = &self.database.form else {
            return Ok(());
        };
        if form.testing {
            return Ok(());
        }
        let (mut profile, password) = form.values(cx)?;
        anyhow::ensure!(
            !form.password_unreadable
                || !password.is_empty()
                || profile.config.kind() == DriverKind::Sqlite,
            "请重新输入密码后保存。"
        );
        let index = form
            .editing
            .as_ref()
            .map(|id| self.database.connection_index(id).context("连接已移除"))
            .transpose()?;
        let mut saved = self.database.snapshot();
        if let Some(index) = index {
            let existing = &self.database.connections[index];
            anyhow::ensure!(existing.can_manage(cx), "请在连接操作结束后保存。");
            profile.group = existing.profile.group.clone();
            if profile.config.kind() == existing.profile.config.kind() {
                profile.command = existing.profile.command.clone();
            }
            saved.connections[index] = profile.clone();
        } else {
            saved.connections.push(profile.clone());
        }
        let protected_password = ProtectedPassword::seal(&profile, &password)?;
        if let Some(protected) = &protected_password {
            saved
                .protected_passwords
                .insert(profile.id.clone(), protected.clone());
        } else {
            saved.protected_passwords.remove(&profile.id);
        }
        self.save_workspace(saved).context("保存数据库连接失败")?;
        let id = profile.id.clone();
        let mut reopen = false;
        if let Some(index) = index {
            let connection = &mut self.database.connections[index];
            reopen = connection.main.connected;
            if profile.config.kind() != connection.profile.config.kind() {
                let mut replacement = DatabaseConnection::new(profile, window, cx);
                replacement.drafts = std::mem::take(&mut connection.drafts);
                *connection = replacement;
            } else {
                connection.profile = profile;
            }
            connection.password = password;
            connection.protected_password = protected_password;
            connection.main.session = None;
            connection.main.connected = false;
            connection.generation += 1;
            connection.query_tabs.clear();
            connection.browse = browser::ConnectionBrowser::default();
            connection.description.clear();
            connection.main.error = false;
            connection.main.message = "配置已保存 · 未连接".into();
        } else {
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = password;
            connection.protected_password = protected_password;
            self.database.connections.push(connection);
        }
        self.database.form = None;
        self.database.focus(window, cx);
        if reopen {
            self.connect_database(&id, window, cx);
        }
        cx.notify();
        Ok(())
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
    fn connect_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || connection.main.connected {
            return;
        }
        let (session, response) = match connection.saved_password().and_then(|password| {
            let session = Session::connect(connection.profile.config.clone(), password.clone())?;
            connection.password = password;
            Ok(session)
        }) {
            Ok(value) => value,
            Err(error) => {
                connection.main.message = format!("{error:#}");
                connection.main.error = true;
                cx.notify();
                return;
            }
        };
        connection.generation += 1;
        let generation = connection.generation;
        let id = connection.profile.id.clone();
        connection.main.session = Some(session);
        connection.main.busy = true;
        connection.main.message = "正在连接…".into();
        connection.main.error = false;
        connection.main.execution = Execution::default();
        connection.main.selected_result = None;
        connection.main.grid.update(cx, |grid, cx| {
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
                connection.main.busy = false;
                connection.main.error = result.is_err();
                match result {
                    Ok(description) => {
                        connection.main.connected = true;
                        connection.description = description.clone();
                        connection.main.message = format!("已连接 · {description}");
                    }
                    Err(error) => {
                        connection.main.connected = false;
                        connection.main.session = None;
                        connection.description.clear();
                        connection.main.message = format!("{error:#}");
                    }
                }
                if connection.main.connected {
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
        let browser::DatabasePage::Query(query) = connection.browse.page else {
            return;
        };
        if connection.profile.config.kind() == DriverKind::Mongodb {
            let database = query
                .map(|i| connection.drafts[i].database.clone())
                .unwrap_or_else(|| connection.profile.config.database());
            if connection.browse.changing_database(&database) {
                return;
            }
        }
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let run_selection = matches!(
            connection.profile.config.kind(),
            DriverKind::Mysql | DriverKind::Sqlite
        );
        let Some(pane) = connection.pane_mut(query) else {
            return;
        };
        if pane.working() || !pane.connected {
            return;
        }
        let command = pane.editor.read(cx).value().to_string();
        let Some(session) = &pane.session else { return };
        let selected = if run_selection {
            pane.editor.read(cx).selected_text().to_string()
        } else {
            String::new()
        };
        let sql = if selected.is_empty() {
            command.clone()
        } else {
            selected
        };
        let response = match session.execute(sql) {
            Ok(response) => response,
            Err(error) => {
                pane.message = format!("{error:#}");
                pane.error = true;
                cx.notify();
                return;
            }
        };
        pane.busy = true;
        pane.message = "正在执行…".into();
        pane.error = false;
        pane.execution = Execution::default();
        pane.selected_result = None;
        match query {
            Some(i) => connection.drafts[i].command = command,
            None => connection.profile.command = command,
        }
        cx.spawn_in(window, async move |view, cx| {
            let result = response.await;
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) else {
                    return;
                };
                let Some(pane) = connection.pane_mut(query) else {
                    return;
                };
                pane.busy = false;
                let cancellation_error = pane.error.then(|| pane.message.clone());
                pane.execution = result.unwrap_or_else(|_| Execution {
                    error: Some("数据库后台线程意外退出，请重新连接".into()),
                    disconnected: true,
                    ..Default::default()
                });
                if pane.execution.disconnected {
                    pane.connected = false;
                    pane.session = None;
                }
                pane.error = pane.execution.error.is_some();
                let elapsed = pane.execution.elapsed.as_millis();
                pane.message = if pane.execution.cancelled {
                    format!(
                        "已请求取消查询 · {elapsed} ms{}",
                        pane.execution
                            .error
                            .as_ref()
                            .map(|error| format!(" · {error}"))
                            .unwrap_or_default()
                    )
                } else if let Some(error) = &pane.execution.error {
                    format!("执行失败 · {elapsed} ms · {error}")
                } else {
                    format!("执行完成 · {elapsed} ms")
                };
                if let Some(error) = cancellation_error {
                    pane.error = true;
                    pane.message.push_str(&format!(" · 取消请求失败：{error}"));
                }
                pane.selected_result = pane.execution.results.len().checked_sub(1);
                let result = pane
                    .selected_result
                    .map(|index| pane.execution.results[index].clone())
                    .unwrap_or_default();
                pane.grid.update(cx, |grid, cx| {
                    grid.delegate_mut().data = result;
                    grid.refresh(cx);
                });
                if query.is_none() && !pane.connected {
                    connection.browse.page = browser::DatabasePage::Objects;
                }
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
        let browser::DatabasePage::Query(query) = connection.browse.page else {
            return;
        };
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let Some(pane) = connection.pane_mut(query) else {
            return;
        };
        if !pane.busy || !pane.connected || pane.cancel_pending {
            return;
        }
        let Some(session) = &pane.session else {
            return;
        };
        let response = match session.cancel() {
            Ok(response) => response,
            Err(error) => {
                pane.message = format!("{error:#}");
                pane.error = true;
                cx.notify();
                return;
            }
        };
        pane.cancel_pending = true;
        pane.message = "正在请求取消查询…".into();
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("查询取消线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(connection) = this.database.connections.iter_mut().find(|connection| {
                    connection.profile.id == id && connection.generation == generation
                }) {
                    let Some(pane) = connection.pane_mut(query) else {
                        return;
                    };
                    pane.cancel_pending = false;
                    if let Err(error) = result {
                        pane.error = true;
                        pane.message = format!("取消失败：{error:#}");
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn disconnect_database(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || !connection.main.connected {
            return;
        }
        connection.main.session = None;
        connection.main.connected = false;
        connection.generation += 1;
        connection.description.clear();
        connection.main.message = "已断开连接".into();
        connection.main.error = false;
        connection.query_tabs.clear();
        connection.browse = browser::ConnectionBrowser::default();
        cx.notify();
    }
    fn remove_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        if !self.database.connections[index].can_manage(cx) {
            return;
        }
        self.database.connections.remove(index);
        if self.database.active.as_deref() == Some(id) {
            self.database.active = self
                .database
                .connections
                .first()
                .map(|connection| connection.profile.id.clone());
        }
        self.database.focus(window, cx);
        self.persist(cx);
        cx.notify();
    }
    pub(super) fn database_explorer(&self, cx: &mut Context<Self>) -> AnyElement {
        self.database_tree(cx)
    }
    pub(super) fn database_center(&self, cx: &mut Context<Self>) -> AnyElement {
        match self
            .database
            .index()
            .map(|index| self.database.connections[index].browse.page)
        {
            Some(browser::DatabasePage::Query(query)) => self.database_query_center(query, cx),
            Some(browser::DatabasePage::Table(_)) => self.database_table_center(cx),
            Some(browser::DatabasePage::NewTable(key)) => self.new_table_center(key, cx),
            _ => self.database_objects_center(cx),
        }
    }
    fn database_query_center(&self, query: Option<usize>, cx: &mut Context<Self>) -> AnyElement {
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
        let Some(pane) = connection.pane(query) else {
            return body.into_any_element();
        };
        let config = &connection.profile.config;
        let (host, port, _, _) = config.endpoint();
        let database = query
            .map(|i| connection.drafts[i].database.clone())
            .unwrap_or_else(|| config.database());
        let endpoint = if let ConnectionConfig::Sqlite(s) = config {
            s.path.display().to_string()
        } else {
            format!(
                "{}:{}{}",
                host,
                port,
                if database.is_empty() {
                    String::new()
                } else {
                    format!(" / {database}")
                }
            )
        };
        let mut results = div().size_full().min_h_0().flex().flex_col();
        let tabs =
            div()
                .id("database-result-tabs")
                .flex()
                .flex_none()
                .overflow_x_scroll()
                .gap_1()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(palette.border)
                .children(pane.execution.results.iter().enumerate().map(
                    |(result_index, result)| {
                        Button::new(("database-result", result_index))
                            .small()
                            .ghost()
                            .when(pane.selected_result == Some(result_index), |button| {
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
                                    let Some(pane) =
                                        this.database.connections[index].pane_mut(query)
                                    else {
                                        return;
                                    };
                                    pane.selected_result = Some(result_index);
                                    let data = pane.execution.results[result_index].clone();
                                    pane.grid.update(cx, |grid, cx| {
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
        if let Some(result) = pane
            .selected_result
            .map(|index| &pane.execution.results[index])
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
                            .disabled(pane.grid.read(cx).selected_cell().is_none())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let Some(pane) = this.database.connections[index].pane(query)
                                    else {
                                        return;
                                    };
                                    let grid = pane.grid.read(cx);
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(index) = this.database.index() {
                                    let Some(pane) = this.database.connections[index].pane(query)
                                    else {
                                        return;
                                    };
                                    if let Some(result) = pane
                                        .selected_result
                                        .map(|index| &pane.execution.results[index])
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
                        DataTable::new(&pane.grid)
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
                    .child(if pane.busy {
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
                        if pane.connected {
                            "已连接"
                        } else {
                            "未连接"
                        },
                        palette,
                    )),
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
                    .when_some(query.filter(|_| !pane.connected && !pane.busy), |bar, i| {
                        bar.child(
                            Button::new("sql-reconnect")
                                .small()
                                .label("连接查询")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(index) = this.database.index() {
                                        this.connect_sql_query(index, i, window, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        Button::new("database-execute")
                            .label(if config.kind().language() == "sql" {
                                "执行 SQL　Ctrl Enter"
                            } else {
                                "执行命令　Ctrl Enter"
                            })
                            .primary()
                            .small()
                            .disabled(pane.working() || !pane.connected)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.run_database(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("database-cancel")
                            .label("取消查询")
                            .small()
                            .disabled(!pane.busy || !pane.connected || pane.cancel_pending)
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
                                    .child(Editor::new(&pane.editor).bordered(false)),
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
                    .text_color(if pane.error {
                        rgb(0xe58b98).into()
                    } else {
                        palette.muted
                    })
                    .child(pane.message.clone()),
            )
            .into_any_element()
    }
    pub(super) fn database_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let form = self.database.form.as_ref().expect("connection form open");
        let reconnect = form
            .editing
            .as_deref()
            .and_then(|id| self.database.connection_index(id))
            .is_some_and(|i| self.database.connections[i].main.connected);
        let kind = form.driver(cx);
        let redis_mode = form.redis_mode(cx);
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
                                    .child("可先测试连接，再保存配置。"),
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
                            .when(kind == DriverKind::Sqlite, |body| {
                                body.child(
                                    div()
                                        .flex()
                                        .items_end()
                                        .gap_2()
                                        .child(field(
                                            "数据库文件",
                                            "database-form-sqlite-path",
                                            &form.sqlite_path,
                                        ))
                                        .child(
                                            Button::new("database-form-sqlite-browse")
                                                .label("浏览…")
                                                .disabled(form.testing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.pick_sqlite_file(false, window, cx)
                                                })),
                                        )
                                        .child(
                                            Button::new("database-form-sqlite-create")
                                                .label("新建文件…")
                                                .disabled(form.testing)
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.pick_sqlite_file(true, window, cx)
                                                })),
                                        ),
                                )
                                .child(
                                    gpui_kit::component::checkbox::Checkbox::new(
                                        "database-form-sqlite-readonly",
                                    )
                                    .label("只读打开")
                                    .checked(form.sqlite_read_only)
                                    .disabled(form.testing)
                                    .on_click(cx.listener(
                                        |this, checked, _, cx| {
                                            if let Some(form) = &mut this.database.form {
                                                form.sqlite_read_only = *checked;
                                                form.message.clear();
                                            }
                                            cx.notify();
                                        },
                                    )),
                                )
                            })
                            .when(kind != DriverKind::Sqlite, |body| {
                                body.child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                        .child("连接地址"),
                                )
                                .when(kind == DriverKind::Redis, |body| {
                                    body.child(
                                        div()
                                            .id("database-form-redis-mode")
                                            .test_support()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .text_color(palette.muted)
                                                    .child("连接模式"),
                                            )
                                            .child(
                                                Select::new(&form.redis_mode)
                                                    .disabled(form.testing),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .gap_4()
                                        .child(field(
                                            match (kind, redis_mode) {
                                                (DriverKind::Redis, "集群") => "集群种子节点",
                                                (DriverKind::Redis, "哨兵") => "哨兵节点",
                                                _ => "主机",
                                            },
                                            "database-form-host",
                                            &form.host,
                                        ))
                                        .child(div().w(px(112.)).flex_none().child(field(
                                            "端口",
                                            "database-form-port",
                                            &form.port,
                                        ))),
                                )
                                .when(kind == DriverKind::Redis && redis_mode != "单机", |body| {
                                    body.child(field(
                                        "其他节点（可选）",
                                        "database-form-redis-nodes",
                                        &form.redis_nodes,
                                    ))
                                })
                                .when(kind == DriverKind::Redis && redis_mode == "哨兵", |body| {
                                    body.child(
                                        div()
                                            .flex()
                                            .gap_4()
                                            .child(field(
                                                "主服务名",
                                                "database-form-sentinel-service",
                                                &form.sentinel_service,
                                            ))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1()
                                                    .child(
                                                        div()
                                                            .text_size(px(12.))
                                                            .text_color(palette.muted)
                                                            .child("哨兵认证"),
                                                    )
                                                    .child(
                                                        Select::new(&form.sentinel_auth)
                                                            .disabled(form.testing),
                                                    ),
                                            ),
                                    )
                                })
                                .when(
                                    !matches!(kind, DriverKind::Redis | DriverKind::Elasticsearch),
                                    |body| {
                                        body.child(
                                            div()
                                                .flex()
                                                .gap_4()
                                                .child(field(
                                                    "数据库",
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
                                    },
                                )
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
                                        .child(field(
                                            "密码",
                                            "database-form-password",
                                            &form.password,
                                        )),
                                )
                            }),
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
                                    .label(if reconnect {
                                        "保存并重新连接"
                                    } else {
                                        "保存"
                                    })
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
