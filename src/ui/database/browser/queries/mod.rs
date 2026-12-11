mod actions;
mod chat2db;
mod completion;
mod explain_view;
mod schema_picker;
mod view;
use actions::query_name;
pub(super) use actions::query_object;
pub(in crate::ui::database) use chat2db::Sidebar as Chat2dbSidebar;
pub(in crate::ui) use completion::bindings as sql_completion_bindings;
pub(in crate::ui::database) use schema_picker::QuerySchemaPicker;

use super::*;
use gpui_kit::component::WindowExt;

enum DatabaseSwitch {
    InSession(oneshot::Receiver<Execution>),
    Reconnect(Session, oneshot::Receiver<anyhow::Result<String>>),
}

fn query_waits_for_database(kind: DriverKind, database: &str) -> bool {
    database.is_empty()
        && matches!(
            kind,
            DriverKind::Postgres | DriverKind::Mongodb | DriverKind::Redis
        )
}

pub(super) fn query_config(
    config: &ConnectionConfig,
    database: &str,
) -> anyhow::Result<ConnectionConfig> {
    let mut config = config.clone();
    match &mut config {
        ConnectionConfig::Mysql { server, .. }
        | ConnectionConfig::Mariadb { server, .. }
        | ConnectionConfig::Postgres { server, .. }
        | ConnectionConfig::Kingbase { server, .. } => server.database = database.into(),
        ConnectionConfig::Mongodb(server) => server.database = database.into(),
        ConnectionConfig::Redis(server) => {
            server.database = database.parse().context("无效的 Redis 库号")?
        }
        ConnectionConfig::Sqlite(_) => {
            anyhow::ensure!(matches!(database, "" | "main"), "无效的 SQLite 查询目标")
        }
        ConnectionConfig::Dameng { server, .. }
        | ConnectionConfig::SqlServer { server, .. }
        | ConnectionConfig::Oracle { server, .. } => {
            if !database.is_empty() {
                server.database = database.to_owned();
            }
        }
        ConnectionConfig::Elasticsearch(_) => {
            anyhow::ensure!(database.is_empty(), "无效的 Elasticsearch 查询目标")
        }
    }
    Ok(config)
}

impl DatabaseSwitch {
    fn start(
        config: &ConnectionConfig,
        password: &str,
        pane: &CommandPane,
        target: &str,
    ) -> anyhow::Result<Self> {
        match config {
            ConnectionConfig::Mysql { .. } | ConnectionConfig::Mariadb { .. } => {
                let command = format!(
                    "USE {}",
                    devkit::database::catalog::quote_identifier(DriverKind::Mysql, target)
                );
                let session = pane.session.as_ref().context("查询连接已关闭")?;
                Ok(Self::InSession(session.execute(command)?))
            }
            ConnectionConfig::Postgres { .. }
            | ConnectionConfig::Kingbase { .. }
            | ConnectionConfig::SqlServer { .. }
            | ConnectionConfig::Dameng { .. }
            | ConnectionConfig::Mongodb(_)
            | ConnectionConfig::Redis(_) => {
                let (session, ready) =
                    Session::connect(query_config(config, target)?, password.into())?;
                Ok(Self::Reconnect(session, ready))
            }
            _ => anyhow::bail!("当前驱动不支持切换数据库"),
        }
    }

    // A failed replacement leaves the original session usable. A lost in-session
    // reply leaves the selected database unknown and requires an explicit reconnect.
    async fn finish(self) -> (anyhow::Result<Option<Session>>, bool) {
        match self {
            Self::Reconnect(session, ready) => (
                ready
                    .await
                    .context("查询后台线程退出")
                    .and_then(|r| r)
                    .map(|_| Some(session)),
                false,
            ),
            Self::InSession(reply) => match reply.await {
                Ok(result) => (
                    match result.error {
                        Some(error) => Err(anyhow::anyhow!(error)),
                        None => Ok(None),
                    },
                    result.disconnected,
                ),
                Err(error) => (
                    Err(anyhow::Error::new(error).context("查询后台线程退出")),
                    true,
                ),
            },
        }
    }
}

impl DatabaseConnection {
    pub(super) fn refresh_database_pickers(
        &self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let names: Vec<SharedString> = self
            .browse
            .nodes
            .iter()
            .filter(|node| node.can_open && self.visible_node(node))
            .filter_map(|node| match &node.object {
                Object::Database(name) => Some(name.clone().into()),
                _ => None,
            })
            .collect();
        for (index, pane) in &self.query_tabs {
            if let Some(picker) = &pane.database_picker {
                let active: SharedString = self.drafts[index].database.clone().into();
                let mut items = names.clone();
                if self.profile.config.system_objects_visibility().is_none()
                    && !active.is_empty()
                    && !items.contains(&active)
                {
                    items.push(active.clone());
                }
                picker.update(cx, |state, cx| {
                    state.set_items(SearchableVec::new(items), window, cx);
                    state.set_selected_value(&active, window, cx);
                });
            }
        }
    }
}

impl Workbench {
    pub(in crate::ui::database) fn new_sql_query(
        &mut self,
        id: &str,
        database: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_database_query(id, database, None, window, cx);
    }

    pub(super) fn new_database_query(
        &mut self,
        id: &str,
        database: &str,
        schema: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_database_query_with_text(id, database, schema, String::new(), window, cx);
    }

    pub(super) fn new_database_query_with_text(
        &mut self,
        id: &str,
        database: &str,
        schema: Option<&str>,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_query_text(id, database, schema, command, window, cx);
    }

    pub(super) fn open_query_text(
        &mut self,
        id: &str,
        database: &str,
        schema: Option<&str>,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.database.connection_index(id)?;
        let connection = &mut self.database.connections[index];
        if !connection.main.connected || connection.browse.changing_database(database) {
            return None;
        }
        let query = connection.insert_query(SqlDraft {
            database: database.into(),
            schema: schema
                .filter(|_| connection.profile.config.kind() != DriverKind::Dameng)
                .map(str::to_owned),
            command,
            ..SqlDraft::default()
        });
        self.open_sql_query(index, query, window, cx);
        Some(query)
    }
    pub(super) fn open_sql_query(
        &mut self,
        index: usize,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connection = &mut self.database.connections[index];
        let Some(draft) = connection.drafts.get(&query) else {
            return;
        };
        if !connection.main.connected || connection.browse.changing_database(&draft.database) {
            return;
        }
        let new_tab = !connection.query_tabs.contains_key(&query);
        let kind = connection.profile.config.kind();
        let workbench = cx.entity().downgrade();
        let tab_orders = &mut self.database.tab_orders;
        let pane = connection.query_tabs.entry(query).or_insert_with(|| {
            let pane = CommandPane::new(
                connection.profile.id.clone(),
                Some(query),
                if kind == DriverKind::Mongodb {
                    "javascript"
                } else {
                    kind.language()
                },
                draft.command.clone(),
                Some(tab_orders.allocate()),
                window,
                cx,
            );
            if completion::supports(kind) {
                completion::install(
                    &pane.editor,
                    workbench,
                    connection.profile.id.clone(),
                    query,
                    kind,
                    cx,
                );
            }
            pane
        });
        if pane.database_picker.is_none()
            && matches!(
                connection.profile.config.kind(),
                DriverKind::Mysql
                    | DriverKind::Postgres
                    | DriverKind::SqlServer
                    | DriverKind::Dameng
                    | DriverKind::Mongodb
                    | DriverKind::Redis
            )
        {
            let picker = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(Vec::<SharedString>::new()),
                    None,
                    window,
                    cx,
                )
                .searchable(true)
            });
            let id = connection.profile.id.clone();
            let subscription = cx.subscribe_in(
                &picker,
                window,
                move |this,
                      picker,
                      event: &SelectEvent<SearchableVec<SharedString>>,
                      window,
                      cx| {
                    if let SelectEvent::Confirm(Some(target)) = event {
                        let Some(index) = this.database.connection_index(&id) else {
                            return;
                        };
                        let old = this.database.connections[index].drafts[&query]
                            .database
                            .clone()
                            .into();
                        picker.update(cx, |state, cx| state.set_selected_value(&old, window, cx));
                        this.switch_query_database(
                            index,
                            query,
                            target.to_string(),
                            false,
                            window,
                            cx,
                        );
                    }
                },
            );
            pane._subscriptions.push(subscription);
            pane.database_picker = Some(picker);
            connection.refresh_database_pickers(window, cx);
        }
        if matches!(kind, DriverKind::Oracle | DriverKind::SqlServer)
            && connection.query_tabs[&query].schema_picker.is_none()
        {
            connection.query_tabs.get_mut(&query).unwrap().schema_picker = Some(
                QuerySchemaPicker::new(connection.profile.id.clone(), query, window, cx),
            );
            connection.load_query_schemas(query, window, cx);
        }
        self.database.active = Some(connection.profile.id.clone());
        self.database.selected_group = None;
        connection.browse.page = DatabasePage::Query(Some(query));
        self.database.focus(window, cx);
        if new_tab {
            self.connect_sql_query(index, query, window, cx);
        }
        cx.notify();
    }

    fn switch_query_database(
        &mut self,
        index: usize,
        query: usize,
        target: String,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let c = &mut self.database.connections[index];
        let current = &c.drafts[&query].database;
        if c.browse.changing_database(current)
            || c.browse.changing_database(&target)
            || Node::find(&c.browse.nodes, &Object::Database(target.clone()))
                .is_none_or(|n| !n.can_open || !c.visible_node(n))
        {
            return;
        }
        let kind = c.profile.config.kind();
        let Some(pane) = c.query_tabs.get_mut(&query) else {
            return;
        };
        if pane.working()
            || !c.main.connected
            || (!pane.connected && !query_waits_for_database(kind, current))
            || current == &target
        {
            return;
        }
        let id = c.profile.id.clone();
        let generation = c.generation;
        if matches!(
            kind,
            DriverKind::Postgres | DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Redis
        ) && pane.show_output
            && !confirmed
        {
            let editor = pane.editor.entity_id();
            let answer = dialogs::confirm(
                format!("切换 {} 数据库", c.profile.config.connection_type().name()),
                format!("将重新连接到 {target}。原会话中未提交的事务会被放弃。"),
                Some("取消"),
                "切换数据库",
                window,
                cx,
            );
            cx.spawn_in(window, async move |view, cx| {
                if answer.await.unwrap_or(false) {
                    let _ = view.update_in(cx, |this, window, cx| {
                        if let Some(index) = this.database.connection_index(&id)
                            && let c = &this.database.connections[index]
                            && c.generation == generation
                            && c.query_tabs
                                .get(&query)
                                .is_some_and(|p| p.editor.entity_id() == editor)
                        {
                            this.switch_query_database(index, query, target, true, window, cx);
                        }
                    });
                }
            })
            .detach();
            return;
        }
        let change = DatabaseSwitch::start(&c.profile.config, &c.password, pane, &target);
        let change = match change {
            Ok(change) => change,
            Err(error) => {
                pane.message = format!("切换数据库失败：{error:#}");
                pane.error = true;
                cx.notify();
                return;
            }
        };
        pane.switching_database = true;
        if let Some(chat) = &mut pane.chat2db {
            chat.cancel();
        }
        pane.editor
            .update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
        pane.message = format!("正在切换到 {target}…");
        pane.error = false;
        cx.spawn_in(window, async move |view, cx| {
            let (reply, disconnected) = change.finish().await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(c) = this
                    .database
                    .connections
                    .iter_mut()
                    .find(|c| c.profile.id == id && c.generation == generation)
                else {
                    return;
                };
                let Some(pane) = c.query_tabs.get_mut(&query) else {
                    return;
                };
                pane.switching_database = false;
                match reply {
                    Ok(session) => {
                        if let Some(session) = session {
                            pane.session = Some(session);
                            pane.connected = true;
                        }
                        pane.message = format!("已连接 · {target}");
                        pane.execution = Execution::default();
                        pane.query_report = None;
                        pane.refresh_catalog_after_run = None;
                        pane.selected_result = None;
                        pane.show_output = false;
                        pane.grid.update(cx, |grid, cx| {
                            grid.delegate_mut().data = ResultSet::default();
                            grid.refresh(cx);
                        });
                        let draft = c.drafts.get_mut(&query).unwrap();
                        draft.database = target;
                        draft.schema = (kind == DriverKind::SqlServer).then(|| "dbo".into());
                        if let Some(chat) = &mut pane.chat2db {
                            chat.reset_scope(window, cx);
                        }
                        c.refresh_database_pickers(window, cx);
                        if kind == DriverKind::SqlServer {
                            c.load_query_schemas(query, window, cx);
                        }
                    }
                    Err(error) => {
                        if disconnected {
                            pane.session = None;
                            pane.connected = false;
                        }
                        pane.message = format!("切换数据库失败：{error:#}");
                        pane.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(in crate::ui::database) fn connect_sql_query(
        &mut self,
        index: usize,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connection = &mut self.database.connections[index];
        if connection
            .browse
            .changing_database(&connection.drafts[&query].database)
        {
            return;
        }
        let Some(pane) = connection.query_tabs.get_mut(&query) else {
            return;
        };
        if !connection.main.connected || pane.working() || pane.connected {
            return;
        }
        let database = &connection.drafts[&query].database;
        if query_waits_for_database(connection.profile.config.kind(), database) {
            pane.message = "请选择数据库后运行查询".into();
            cx.notify();
            return;
        }
        let schema = if matches!(
            connection.profile.config.kind(),
            DriverKind::Postgres | DriverKind::Oracle
        ) {
            connection.drafts[&query].schema.clone()
        } else {
            None
        };
        let (session, ready) =
            match query_config(&connection.profile.config, database).and_then(|config| {
                Session::connect_in_schema(config, connection.password.clone(), schema)
            }) {
                Ok(session) => session,
                Err(error) => {
                    pane.error = true;
                    pane.message = format!("{error:#}");
                    cx.notify();
                    return;
                }
            };
        pane.busy = true;
        pane.session = Some(session);
        pane.message = "正在连接查询数据库…".into();
        pane.error = false;
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        cx.spawn_in(window, async move |view, cx| {
            let result = ready
                .await
                .context("数据库后台线程意外退出")
                .and_then(|r| r);
            let _ = view.update_in(cx, |this, _, cx| {
                let Some(pane) = this
                    .database
                    .connections
                    .iter_mut()
                    .find(|c| c.profile.id == id && c.generation == generation)
                    .and_then(|c| c.query_tabs.get_mut(&query))
                else {
                    return;
                };
                pane.busy = false;
                pane.connected = result.is_ok();
                pane.error = result.is_err();
                pane.message = match result {
                    Ok(description) => format!("已连接 · {description}"),
                    Err(error) => {
                        pane.session = None;
                        format!("{error:#}")
                    }
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn close_sql_query(
        &mut self,
        id: &str,
        query: usize,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if connection
            .query_tabs
            .get(&query)
            .is_none_or(CommandPane::working)
        {
            return;
        }
        if !connection.query_is_dirty(query, cx) {
            self.finish_close_query(id, query, cx);
            return;
        }
        let id = id.to_owned();
        let view = cx.entity().downgrade();
        let name = connection
            .saved_queries
            .get(&query)
            .map_or_else(|| "无标题查询".into(), |draft| query_name(query, draft));
        dialogs::open(
            w,
            cx,
            dialogs::COMPACT,
            tr("保存查询修改？"),
            move |dialog, _, cx| {
                let (save, discard) = (view.clone(), view.clone());
                let (save_id, discard_id) = (id.clone(), id.clone());
                dialog
                    .overlay_closable(false)
                    .on_ok(|_, _, _| false)
                    .child(
                        dialogs::body().child(
                            dialogs::description(cx)
                                .id("query-close-detail")
                                .test_support()
                                .child(format!("「{name}」有未保存的修改。")),
                        ),
                    )
                    .footer(
                        dialogs::footer(cx)
                            .child(
                                dialogs::button("query-close-cancel")
                                    .ghost()
                                    .label(tr("取消"))
                                    .on_click(|_, w, cx| w.close_dialog(cx)),
                            )
                            .child(
                                dialogs::button("query-close-discard")
                                    .label(tr("不保存"))
                                    .on_click(move |_, w, cx| {
                                        w.close_dialog(cx);
                                        let _ = discard.update(cx, |wb, cx| {
                                            wb.finish_close_query(&discard_id, query, cx)
                                        });
                                    }),
                            )
                            .child(
                                dialogs::button("query-close-save")
                                    .primary()
                                    .label(tr("保存"))
                                    .on_click(move |_, w, cx| {
                                        w.close_dialog(cx);
                                        let _ = save.update(cx, |wb, cx| {
                                            wb.save_query(&save_id, query, true, w, cx)
                                        });
                                    }),
                            ),
                    )
            },
        );
    }

    pub(super) fn finish_close_query(&mut self, id: &str, query: usize, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection
            .query_tabs
            .get(&query)
            .is_none_or(CommandPane::working)
        {
            return;
        }
        connection.query_tabs.remove(&query);
        if let Some(saved) = connection.saved_queries.get(&query) {
            connection.drafts.insert(query, saved.clone());
        } else {
            connection.drafts.remove(&query);
        }
        if connection.browse.page == DatabasePage::Query(Some(query)) {
            connection.browse.page = DatabasePage::Objects;
        }
        cx.notify();
    }

    pub(super) fn sql_query_tab(
        &self,
        connection: &DatabaseConnection,
        query: usize,
        pane: &CommandPane,
        active_connection: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let draft = &connection.drafts[&query];
        let name = if connection.saved_queries.contains_key(&query) {
            query_name(query, draft)
        } else {
            "无标题查询".to_owned()
        };
        let dirty = connection.query_is_dirty(query, cx);
        let connection_id = SharedString::from(connection.profile.id.clone());
        let select = connection_id.clone();
        let close = connection_id.clone();
        let middle_close = connection_id.clone();
        let tab = DatabasePage::Query(Some(query));
        let label = match (connection.profile.config.kind(), &draft.schema) {
            (DriverKind::Redis, _) => format!("{name} · 库 {}", draft.database),
            (DriverKind::Postgres, Some(schema)) => format!("{name} · {}.{schema}", draft.database),
            _ => name,
        };
        div()
            .id(("sql-query-tab", query))
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .pl_2()
            .pr_1()
            .gap_1()
            .border_r_1()
            .border_color(palette.border)
            .bg(if active_connection && connection.browse.page == tab {
                palette.tint
            } else {
                palette.background
            })
            .cursor_pointer()
            .child(div().text_size(ui_px(12.)).child(if dirty {
                format!("{label} *")
            } else {
                label
            }))
            .child(
                Button::new(("sql-query-close", query))
                    .small()
                    .ghost()
                    .icon(action_icon(assets::IconName::X, !pane.working()))
                    .accessibility_label(tr("关闭"))
                    .disabled(pane.working())
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.close_database_page(&close, tab, w, cx);
                    })),
            )
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if event.is_middle_click() {
                    cx.stop_propagation();
                    this.close_database_page(&middle_close, tab, w, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate_database_page(&select, tab, window, cx);
            }))
            .into_any_element()
    }
}
