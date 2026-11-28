use super::*;

impl Workbench {
    pub(super) fn new_sql_query(
        &mut self,
        id: &str,
        database: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.main.connected {
            return;
        }
        let object = Object::Folder {
            database: database.into(),
            section: Section::Queries,
        };
        let Some(folder) = Node::find_mut(&mut connection.browse.nodes, &object) else {
            return;
        };
        let query = connection.drafts.len();
        connection.drafts.push(SqlDraft {
            database: database.into(),
            command: String::new(),
        });
        let node = Node::query(database, query);
        connection.browse.selected = Some(node.object.clone());
        connection.browse.list_selection = Some(node.object.clone());
        folder.expanded = true;
        folder.children.push(node);
        self.open_sql_query(index, query, window, cx);
        self.persist(cx);
    }
    pub(super) fn open_sql_query(
        &mut self,
        index: usize,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let connection = &mut self.database.connections[index];
        let Some(draft) = connection.drafts.get(query) else {
            return;
        };
        if !connection.main.connected {
            return;
        }
        let new_tab = !connection.query_tabs.contains_key(&query);
        connection.query_tabs.entry(query).or_insert_with(|| {
            CommandPane::new(
                connection.profile.id.clone(),
                Some(query),
                "sql",
                draft.command.clone(),
                window,
                cx,
            )
        });
        self.database.active = Some(connection.profile.id.clone());
        self.database.selected_group = None;
        connection.browse.page = DatabasePage::Query(Some(query));
        self.database.focus(window, cx);
        if new_tab {
            self.connect_sql_query(index, query, window, cx);
        }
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
        let Some(pane) = connection.query_tabs.get_mut(&query) else {
            return;
        };
        if !connection.main.connected || pane.working() || pane.connected {
            return;
        }
        let mut config = connection.profile.config.clone();
        let (ConnectionConfig::Mysql(server) | ConnectionConfig::Postgres(server)) = &mut config
        else {
            return;
        };
        server.database = connection.drafts[query].database.clone();
        let (session, ready) = match Session::connect(config, connection.password.clone()) {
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

    fn close_sql_query(&mut self, query: usize, cx: &mut Context<Self>) {
        let Some(index) = self.database.index() else {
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
        if connection.browse.page == DatabasePage::Query(Some(query)) {
            connection.browse.page = DatabasePage::Objects;
        }
        cx.notify();
    }

    pub(super) fn sql_query_tab(
        &self,
        query: usize,
        pane: &CommandPane,
        page: DatabasePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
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
            .bg(if page == DatabasePage::Query(Some(query)) {
                palette.tint
            } else {
                palette.background
            })
            .cursor_pointer()
            .child(
                div()
                    .text_size(px(12.))
                    .child(format!("查询 {}", query + 1)),
            )
            .child(
                Button::new(("sql-query-close", query))
                    .small()
                    .ghost()
                    .label("×")
                    .disabled(pane.working())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_sql_query(query, cx);
                    })),
            )
            .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.is_middle_click() {
                    cx.stop_propagation();
                    this.close_sql_query(query, cx);
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(index) = this.database.index() {
                    this.open_sql_query(index, query, window, cx);
                }
            }))
            .into_any_element()
    }
}
