use super::*;

impl ConnectionFeedback {
    pub(super) fn success(description: String, cx: &mut Context<Workbench>) -> Self {
        let timer = cx.background_executor().timer(Duration::from_secs(3));
        let dismiss = cx.spawn(async move |view, cx| {
            timer.await;
            let _ = view.update(cx, |this, cx| {
                if let Some(form) = &mut this.database.form {
                    form.feedback = Self::Hidden;
                    cx.notify();
                }
            });
        });
        Self::Success {
            message: format!("连接成功 · {description}"),
            _dismiss: dismiss,
        }
    }
    pub(super) fn message(&self) -> &str {
        match self {
            Self::Hidden => "",
            Self::Testing => "正在测试连接…",
            Self::Success { message, .. } | Self::TestError(message) | Self::FormError(message) => {
                message
            }
        }
    }
    pub(super) fn is_error(&self) -> bool {
        matches!(self, Self::TestError(_) | Self::FormError(_))
    }
    fn clear_on_edit(&mut self) -> bool {
        if matches!(
            self,
            Self::FormError(_) | Self::Success { .. } | Self::Testing
        ) {
            *self = Self::Hidden;
            true
        } else {
            false
        }
    }
}
impl ConnectionForm {
    pub(super) fn testing(&self) -> bool {
        matches!(self.test_status, ConnectionTestStatus::Testing(_))
    }

    fn parameters_changed(&mut self) -> bool {
        let had_test = self.test_status != ConnectionTestStatus::Untested;
        self.test_status = ConnectionTestStatus::Untested;
        self.feedback.clear_on_edit() || had_test
    }

    fn finish_test(&mut self, result: anyhow::Result<String>, cx: &mut Context<Workbench>) {
        (self.test_status, self.feedback) = match result {
            Ok(description) => (
                ConnectionTestStatus::Passed,
                ConnectionFeedback::success(description, cx),
            ),
            Err(error) => (
                ConnectionTestStatus::Failed,
                ConnectionFeedback::TestError(format!("{error:#}")),
            ),
        };
    }

    fn database_placeholder(kind: DriverKind) -> &'static str {
        if kind == DriverKind::Postgres {
            tr("留空连接与用户名同名的数据库")
        } else if kind == DriverKind::Oracle {
            "例如 FREEPDB1"
        } else if kind == DriverKind::SqlServer {
            "留空使用登录用户的默认数据库"
        } else if kind == DriverKind::Dameng {
            "留空使用登录用户的默认模式"
        } else {
            "数据库名"
        }
    }
    fn credential_fields(&self, kind: DriverKind, cx: &App) -> (bool, bool) {
        match kind {
            DriverKind::Mongodb => {
                let password = self
                    .mongo_auth
                    .read(cx)
                    .selected_value()
                    .is_some_and(|v| v == "密码");
                (password, password)
            }
            DriverKind::Redis => match self
                .redis_auth
                .read(cx)
                .selected_value()
                .map(|v| v.as_ref())
            {
                Some("用户名和密码") => (true, true),
                Some("密码") => (false, true),
                _ => (false, false),
            },
            DriverKind::Sqlite => (false, false),
            _ => (true, true),
        }
    }
    pub(super) fn redis_mode<'a>(&'a self, cx: &'a App) -> &'a str {
        self.redis_mode
            .read(cx)
            .selected_value()
            .map(|s| s.as_ref())
            .unwrap_or("单机")
    }
    fn update_default_port(&mut self, window: &mut Window, cx: &mut Context<Workbench>) {
        let kind = self.connection_type.driver();
        let port = if kind == DriverKind::Redis && self.redis_mode(cx) == "哨兵" {
            26379
        } else {
            self.connection_type.port()
        };
        if self.port.read(cx).value() == self.previous_default_port.to_string() {
            self.port.update(cx, |state, cx| {
                state.set_value(port.to_string(), window, cx)
            });
        }
        self.previous_default_port = port;
    }
    pub(super) fn values(&self, cx: &App) -> anyhow::Result<(ConnectionProfile, String)> {
        let kind = self.connection_type.driver();
        let (with_user, with_password) = self.credential_fields(kind, cx);
        let password = if with_password {
            self.password.read(cx).value().to_string()
        } else {
            String::new()
        };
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
            user: if with_user {
                self.user.read(cx).value().trim().into()
            } else {
                String::new()
            },
            database: if matches!(
                kind,
                DriverKind::Postgres
                    | DriverKind::Dameng
                    | DriverKind::SqlServer
                    | DriverKind::Oracle
            ) {
                self.database.read(cx).value().trim().into()
            } else {
                kind.default_database().into()
            },
            tls: self.tls,
        };
        let config = match kind {
            DriverKind::Sqlite => ConnectionConfig::Sqlite(SqliteConfig {
                path: self.sqlite_path.read(cx).value().trim().into(),
            }),
            DriverKind::Mysql if self.connection_type == ConnectionType::Mariadb => {
                ConnectionConfig::mariadb(server)
            }
            DriverKind::Mysql => ConnectionConfig::mysql(server),
            DriverKind::Postgres if self.connection_type == ConnectionType::Kingbase => {
                ConnectionConfig::kingbase(server)
            }
            DriverKind::Postgres => ConnectionConfig::postgres(server),
            DriverKind::Dameng => ConnectionConfig::Dameng {
                server,
                show_system_objects: false,
            },
            DriverKind::SqlServer => ConnectionConfig::SqlServer {
                server,
                trust_server_certificate: self.trust_server_certificate,
                show_system_objects: false,
            },
            DriverKind::Oracle => ConnectionConfig::Oracle {
                server,
                show_system_objects: false,
            },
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
                    database: 0,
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
        if kind == DriverKind::Redis && with_password && !with_user {
            anyhow::ensure!(!password.is_empty(), "请填写 Redis 验证密码");
        }
        if with_user && matches!(kind, DriverKind::Mongodb | DriverKind::Redis) {
            anyhow::ensure!(!config.endpoint().2.is_empty(), "请填写验证用户名");
        }
        anyhow::ensure!(
            !matches!(kind, DriverKind::Mongodb | DriverKind::Elasticsearch)
                || !config.endpoint().2.is_empty()
                || password.is_empty(),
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
            password,
        ))
    }
}

impl Workbench {
    pub(in crate::ui) fn open_database_form(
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
        let connection_type = connection
            .map(|connection| connection.profile.config.connection_type())
            .unwrap_or_default();
        let kind = connection_type.driver();
        let server = connection
            .map(|connection| {
                let config = &connection.profile.config;
                let (host, port, user, tls) = config.endpoint();
                ServerConfig {
                    host: host.into(),
                    port,
                    user: user.into(),
                    database: match config {
                        ConnectionConfig::Postgres { server: s, .. }
                        | ConnectionConfig::Kingbase { server: s, .. } => s.database.clone(),
                        _ => config.database(),
                    },
                    tls,
                }
            })
            .unwrap_or_else(|| ServerConfig {
                host: "127.0.0.1".into(),
                port: connection_type.port(),
                user: connection_type.default_user().into(),
                database: kind.default_database().into(),
                tls: false,
            });
        let name_value = connection
            .map(|connection| connection.profile.name.clone())
            .unwrap_or_default();
        let password_value = connection
            .map(DatabaseConnection::saved_password)
            .unwrap_or_default();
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
        let mongo_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "密码".into()],
                Some(IndexPath::new(usize::from(
                    kind == DriverKind::Mongodb && !server.user.is_empty(),
                ))),
                window,
                cx,
            )
        });
        let redis_auth_index = if kind != DriverKind::Redis {
            0
        } else if !server.user.is_empty() {
            2
        } else if !password_value.is_empty() {
            1
        } else {
            0
        };
        let redis_auth = cx.new(|cx| {
            SelectState::new(
                vec!["无认证".into(), "密码".into(), "用户名和密码".into()],
                Some(IndexPath::new(redis_auth_index)),
                window,
                cx,
            )
        });
        let name = input(name_value, "例如：本地开发库", window, cx);
        let host = input(server.host, "主机或 IP 地址", window, cx);
        let port = input(server.port.to_string(), "端口", window, cx);
        let user = input(server.user, "用户名", window, cx);
        let password = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(password_value)
                .placeholder(tr("连接密码"))
                .masked(true)
        });
        let database = input(
            server.database,
            ConnectionForm::database_placeholder(kind),
            window,
            cx,
        );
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
        let mut subscriptions = Vec::from(
            [&redis_mode, &mongo_auth, &redis_auth, &sentinel_auth].map(|select| {
                cx.subscribe_in(
                    select,
                    window,
                    |this, _, _: &SelectEvent<Vec<SharedString>>, window, cx| {
                        if let Some(form) = &mut this.database.form {
                            form.update_default_port(window, cx);
                            form.parameters_changed();
                            cx.notify();
                        }
                    },
                )
            }),
        );
        subscriptions.push(cx.subscribe_in(
            &password,
            window,
            |_, password, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) && password.read(cx).text().len() == 0 {
                    password.update(cx, |state, cx| state.set_masked(true, window, cx));
                }
            },
        ));
        subscriptions.extend(
            [
                &name,
                &host,
                &port,
                &user,
                &password,
                &sqlite_path,
                &database,
                &auth_database,
                &redis_nodes,
                &sentinel_service,
            ]
            .map(|input| {
                cx.subscribe(input, |this, input, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(form) = &mut this.database.form
                    {
                        let changed = if input == form.name {
                            form.feedback.clear_on_edit()
                        } else {
                            form.parameters_changed()
                        };
                        if changed {
                            cx.notify();
                        }
                    }
                })
            }),
        );
        self.database.form = Some(ConnectionForm {
            id: rand::random(),
            editing,
            group,
            name,
            connection_type,
            host,
            port,
            user,
            password,
            sqlite_path,
            database,
            mongo_auth,
            redis_auth,
            auth_database,
            redis_mode,
            redis_nodes,
            sentinel_service,
            sentinel_auth,
            previous_default_port: if mode_index == 2 {
                26379
            } else {
                connection_type.port()
            },
            body_scroll: ScrollHandle::new(),
            tls: server.tls,
            trust_server_certificate: connection.is_some_and(|c| {
                matches!(
                    c.profile.config,
                    ConnectionConfig::SqlServer {
                        trust_server_certificate: true,
                        ..
                    }
                )
            }),
            feedback: ConnectionFeedback::Hidden,
            test_status: ConnectionTestStatus::Untested,
            _subscriptions: subscriptions,
        });
        self.database.focus(window, cx);
        cx.notify();
    }
    pub(super) fn select_database_form_type(
        &mut self,
        connection_type: ConnectionType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing() || form.connection_type == connection_type {
            return;
        }
        let previous = std::mem::replace(&mut form.connection_type, connection_type);
        form.trust_server_certificate = false;
        let kind = connection_type.driver();
        form.update_default_port(window, cx);
        if form.user.read(cx).value() == previous.default_user() {
            form.user.update(cx, |state, cx| {
                state.set_value(connection_type.default_user(), window, cx)
            });
        }
        form.database.update(cx, |state, cx| {
            state.set_placeholder(ConnectionForm::database_placeholder(kind), window, cx);
            state.set_value(kind.default_database(), window, cx)
        });
        form.parameters_changed();
        form.body_scroll.set_offset(Point::default());
        form.name.focus_handle(cx).focus(window, cx);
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
                    .filter(|f| f.id == id && f.connection_type == ConnectionType::Sqlite)
                else {
                    return;
                };
                match result {
                    Ok(Some(path)) => {
                        form.sqlite_path.update(cx, |s, cx| {
                            s.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                        form.parameters_changed();
                    }
                    Ok(None) => return,
                    Err(error) => {
                        form.feedback = ConnectionFeedback::FormError(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn save_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.try_save_database_form(window, cx)
            && let Some(form) = &mut self.database.form
        {
            form.feedback = ConnectionFeedback::FormError(format!("{error:#}"));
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
        if form.testing() {
            return Ok(());
        }
        let (mut profile, password) = form.values(cx)?;
        let index = form
            .editing
            .as_ref()
            .map(|id| self.database.connection_index(id).context("连接已移除"))
            .transpose()?;
        let mut snapshot = self.workspace_snapshot(self.api.snapshot());
        let saved = &mut snapshot.database;
        if let Some(index) = index {
            let existing = &self.database.connections[index];
            anyhow::ensure!(existing.can_manage(cx), "请在连接操作结束后保存。");
            anyhow::ensure!(
                !existing
                    .query_tabs
                    .keys()
                    .any(|&query| existing.query_is_dirty(query, cx)),
                "请先保存或关闭该连接中有未保存修改的查询。"
            );
            profile.group = existing.profile.group.clone();
            if profile.config.kind() == existing.profile.config.kind()
                && let Some(show) = existing.profile.config.system_objects_visibility()
            {
                profile.config.set_system_objects_visibility(show);
            }
            if profile.config.kind() == DriverKind::Elasticsearch
                && existing.profile.config.kind() == DriverKind::Elasticsearch
            {
                profile.command = existing.profile.command.clone();
            }
            saved.connections[index] = profile.clone();
        } else {
            saved.connections.push(profile.clone());
        }
        let saved_password = SavedPassword::new(password.clone());
        if let Some(password) = &saved_password {
            saved.passwords.insert(profile.id.clone(), password.clone());
        } else {
            saved.passwords.remove(&profile.id);
        }
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                if let Err(error) = result.context("保存数据库连接失败") {
                    if let Some(form) = &mut this.database.form {
                        form.feedback = ConnectionFeedback::FormError(format!("{error:#}"));
                    }
                    return;
                }
                this.apply_database_form(profile, password, saved_password, index, window, cx);
            },
        );
        Ok(())
    }

    fn apply_database_form(
        &mut self,
        profile: ConnectionProfile,
        password: String,
        saved_password: Option<SavedPassword>,
        index: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = profile.id.clone();
        let mut reopen = false;
        if let Some(index) = index {
            let connection = &mut self.database.connections[index];
            reopen = connection.main.connected;
            if profile.config.kind() != connection.profile.config.kind() {
                let mut replacement = DatabaseConnection::new(profile, window, cx);
                replacement.object_column_widths =
                    std::mem::take(&mut connection.object_column_widths);
                replacement.saved_queries = std::mem::take(&mut connection.saved_queries);
                replacement.next_query = connection.next_query;
                *connection = replacement;
            } else {
                connection.profile = profile;
            }
            connection.password = password;
            connection.saved_password = saved_password;
            connection.main.session = None;
            connection.main.connected = false;
            connection.main.tab_order = None;
            connection.generation += 1;
            connection.query_tabs.clear();
            connection.drafts = connection.saved_queries.clone();
            connection.browse = browser::ConnectionBrowser::default();
            connection.description.clear();
            connection.main.error = false;
            connection.main.message = "配置已保存 · 未连接".into();
        } else {
            let mut connection = DatabaseConnection::new(profile, window, cx);
            connection.password = password;
            connection.saved_password = saved_password;
            self.database.connections.push(connection);
        }
        self.database.form = None;
        self.database.focus(window, cx);
        if reopen {
            self.connect_database(&id, window, cx);
        }
        cx.notify();
    }
    fn test_database_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.database.form else {
            return;
        };
        if form.testing() {
            return;
        }
        let connection = form
            .values(cx)
            .and_then(|(profile, password)| Session::connect(profile.config, password));
        let (session, response) = match connection {
            Ok(value) => value,
            Err(error) => {
                form.finish_test(Err(error), cx);
                cx.notify();
                return;
            }
        };
        let attempt = ConnectionTestStatus::Testing(rand::random());
        form.test_status = attempt;
        form.feedback = ConnectionFeedback::Testing;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("连接测试线程意外退出")
                .and_then(|result| result);
            drop(session);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(form) = &mut this.database.form
                    && form.test_status == attempt
                {
                    form.finish_test(result, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    pub(in crate::ui) fn database_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let form = self.database.form.as_ref().expect("connection form open");
        let testing = form.testing();
        let reconnect = form
            .editing
            .as_deref()
            .and_then(|id| self.database.connection_index(id))
            .is_some_and(|i| self.database.connections[i].main.connected);
        let connection_type = form.connection_type;
        let kind = connection_type.driver();
        let redis_mode = form.redis_mode(cx);
        let (with_user, with_password) = form.credential_fields(kind, cx);
        let type_choices = ConnectionType::ALL.map(|choice| {
            let selected = choice == connection_type;
            Button::new(("database-form-driver", choice as usize))
                .ghost()
                .selected(selected)
                .toggled(selected)
                .disabled(testing)
                .accessibility_label(choice.name())
                .w_full()
                .h(px(34.))
                .px_2()
                .rounded_md()
                .text_size(ui_px(13.))
                .when(selected, |button| {
                    button
                        .bg(palette.tint)
                        .border_1()
                        .border_color(palette.accent.opacity(0.42))
                        .text_color(palette.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(database_product_icon(choice, 26.))
                        .child(div().min_w_0().text_ellipsis().child(choice.name())),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.select_database_form_type(choice, window, cx);
                }))
        });
        let caption = |label| {
            div()
                .text_size(ui_px(12.))
                .text_color(palette.muted)
                .child(tr(label))
        };
        let input_field = |label, id: &'static str, input: Input| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(label))
                .child(div().id(id).test_support().child(input.disabled(testing)))
        };
        let field =
            |label, id, state: &Entity<InputState>| input_field(label, id, Input::new(state));
        let select = |label, id: &'static str, state: &Entity<ChoiceState>| {
            div()
                .id(id)
                .test_support()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(caption(label))
                .child(Select::new(state).disabled(testing))
        };
        let driver_rail = div()
            .id("database-form-driver-list")
            .test_support()
            .aria_label(tr("数据库类型"))
            .w(ui_px(220.))
            .flex_none()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(palette.border)
            .bg(palette.soft.opacity(0.54))
            .px_2()
            .py_3()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                caption("数据库类型")
                    .px_2()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .children(type_choices);
        let body = div()
            .id("database-form-body")
            .test_support()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&form.body_scroll)
            .px(px(20.))
            .py(px(18.))
            .flex()
            .flex_col()
            .gap_3()
            .child(database_connection_diagram(
                palette,
                form.test_status,
                cx.global::<Theme>(),
            ))
            .child(field("连接名称", "database-form-name", &form.name));
        let body = if kind == DriverKind::Sqlite {
            body.child(field(
                "数据库文件",
                "database-form-sqlite-path",
                &form.sqlite_path,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        dialogs::button("database-form-sqlite-browse")
                            .label(tr("浏览…"))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_sqlite_file(false, window, cx);
                            })),
                    )
                    .child(
                        dialogs::button("database-form-sqlite-create")
                            .label(tr("新建文件…"))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.pick_sqlite_file(true, window, cx);
                            })),
                    ),
            )
            .child(caption("连接名称留空时使用文件名。"))
        } else {
            let host_label = match (kind, redis_mode) {
                (DriverKind::Redis, "集群") => "集群种子节点",
                (DriverKind::Redis, "哨兵") => "哨兵节点",
                _ => "主机",
            };
            body.when(kind == DriverKind::Redis, |body| {
                body.child(select(
                    "连接模式",
                    "database-form-redis-mode",
                    &form.redis_mode,
                ))
            })
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(field(host_label, "database-form-host", &form.host).flex_1())
                    .child(field("端口", "database-form-port", &form.port).w(px(100.))),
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
                        .gap_3()
                        .child(
                            field(
                                "主服务名",
                                "database-form-sentinel-service",
                                &form.sentinel_service,
                            )
                            .flex_1(),
                        )
                        .child(
                            select(
                                "哨兵认证",
                                "database-form-sentinel-auth",
                                &form.sentinel_auth,
                            )
                            .flex_1(),
                        ),
                )
            })
            .when(
                matches!(
                    kind,
                    DriverKind::Postgres
                        | DriverKind::Dameng
                        | DriverKind::SqlServer
                        | DriverKind::Oracle
                ),
                |body| {
                    body.child(field(
                        match kind {
                            DriverKind::Oracle => "服务名（Service Name）",
                            DriverKind::Dameng => "初始模式（可选）",
                            _ => "初始数据库（可选）",
                        },
                        "database-form-database",
                        &form.database,
                    ))
                },
            )
            .when(
                matches!(kind, DriverKind::Mongodb | DriverKind::Redis),
                |body| {
                    let auth = if kind == DriverKind::Mongodb {
                        &form.mongo_auth
                    } else {
                        &form.redis_auth
                    };
                    body.child(select("验证", "database-form-auth-mode", auth))
                },
            )
            .when(with_password, |body| {
                let password = Input::new(&form.password)
                    .content_type(InputContentType::Password)
                    .when(form.password.read(cx).text().len() > 0, Input::mask_toggle);
                body.child(
                    div()
                        .flex()
                        .gap_3()
                        .when(with_user, |row| {
                            row.child(field("用户名", "database-form-user", &form.user).flex_1())
                        })
                        .child(input_field("密码", "database-form-password", password).flex_1()),
                )
            })
            .when(kind == DriverKind::Mongodb && with_user, |body| {
                body.child(field(
                    "认证数据库",
                    "database-form-auth-database",
                    &form.auth_database,
                ))
            })
            .child(
                div()
                    .id("database-form-tls")
                    .self_start()
                    .test_support()
                    .child(
                        Checkbox::new("database-form-tls-toggle")
                            .label(tr(if kind == DriverKind::SqlServer {
                                "要求全程 TLS 加密"
                            } else {
                                "启用 TLS（验证证书）"
                            }))
                            .checked(form.tls)
                            .disabled(testing)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                if let Some(form) = &mut this.database.form {
                                    form.tls = *checked;
                                    if !checked {
                                        form.trust_server_certificate = false;
                                    }
                                    form.parameters_changed();
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .when(kind == DriverKind::SqlServer, |body| {
                body.child(
                    div()
                        .id("database-form-trust-server-certificate")
                        .test_support()
                        .self_start()
                        .child(
                            Checkbox::new("database-form-trust-toggle")
                                .label(tr("信任服务器证书（跳过验证）"))
                                .checked(form.trust_server_certificate)
                                .disabled(!form.tls || testing)
                                .on_change(cx.listener(|this, checked, _, cx| {
                                    if let Some(form) = &mut this.database.form {
                                        form.trust_server_certificate = *checked;
                                        form.parameters_changed();
                                        cx.notify();
                                    }
                                })),
                        ),
                )
            })
        };
        let title = tr(if form.editing.is_some() {
            "编辑数据库连接"
        } else {
            "新建数据库连接"
        });
        let theme = cx.global::<Theme>();
        let (status_icon, status_color) = if form.feedback.is_error() {
            (assets::IconName::CircleAlert, theme.danger)
        } else if testing {
            (assets::IconName::Info, palette.accent)
        } else {
            (assets::IconName::Check, theme.success)
        };
        let message = form.feedback.message();
        let feedback = (!message.is_empty()).then(|| {
            div()
                .id("database-form-message")
                .test_support()
                .absolute()
                .left_3()
                .right_3()
                .bottom_3()
                .occlude()
                .flex()
                .items_start()
                .gap_2()
                .pl_3()
                .pr(px(40.))
                .py_2()
                .min_h(px(36.))
                .rounded_md()
                .bg(theme.background.blend(status_color.opacity(0.12)))
                .border_1()
                .border_color(status_color.opacity(0.35))
                .shadow_sm()
                .child(
                    Icon::new(status_icon)
                        .size(px(15.))
                        .text_color(status_color),
                )
                .child(
                    div()
                        .id("database-form-message-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .child(Label::new(message.to_owned()).text_size(ui_px(12.))),
                )
                .child(
                    Button::new("database-form-message-close")
                        .small()
                        .ghost()
                        .absolute()
                        .top_1()
                        .right_1()
                        .size(px(28.))
                        .icon(Icon::new(assets::IconName::X))
                        .accessibility_label(tr("关闭提示"))
                        .tooltip(tr("关闭提示"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(form) = &mut this.database.form {
                                form.feedback = ConnectionFeedback::Hidden;
                                cx.notify();
                            }
                        })),
                )
        });
        let save_style = ButtonCustomVariant::new(cx)
            .color(palette.accent)
            .foreground(if self.workspace.dark {
                palette.background
            } else {
                palette.panel
            })
            .hover(palette.accent.opacity(0.96))
            .active(palette.accent.opacity(0.9));
        dialogs::overlay(cx)
            .child(
                dialogs::surface(cx)
                    .id("database-connection-form")
                    .test_support()
                    .w(px(dialogs::EDITOR))
                    .h(px(610.))
                    .child(
                        dialogs::header_row(cx)
                            .child(
                                div()
                                    .size(px(32.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_md()
                                    .bg(palette.tint)
                                    .text_color(palette.accent)
                                    .child(Icon::new(assets::IconName::Database).size(px(16.))),
                            )
                            .child(
                                div()
                                    .id("workbench-dialog-title")
                                    .test_support()
                                    .aria_label(title)
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(ui_px(16.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                dialogs::style_close(Button::new("database-form-close"))
                                    .icon(action_icon(assets::IconName::X, true))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.database.close_form();
                                        this.focus_current(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div().flex().min_h_0().flex_1().child(driver_rail).child(
                            div()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(body)
                                .children(feedback),
                        ),
                    )
                    .child(
                        dialogs::footer(cx)
                            .child(
                                dialogs::button("database-test")
                                    .label(tr(if testing {
                                        "测试连接中…"
                                    } else {
                                        "测试连接"
                                    }))
                                    .disabled(testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.test_database_form(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(
                                dialogs::button("database-form-cancel")
                                    .ghost()
                                    .label(tr("取消"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.database.close_form();
                                        this.focus_current(window, cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                dialogs::button("database-form-save")
                                    .label(tr(if reconnect {
                                        "保存并重新连接"
                                    } else {
                                        "保存"
                                    }))
                                    .custom(save_style)
                                    .when(!testing, |button| button.bg(palette.accent))
                                    .disabled(testing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_database_form(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}
