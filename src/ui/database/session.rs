use super::*;

impl CommandPane {
    fn show_preview(&mut self, data: ResultSet, cx: &mut Context<Workbench>) {
        if !self.session.as_ref().is_some_and(Session::can_show_preview) {
            return;
        }
        let Some(report) = &mut self.query_report else {
            return;
        };
        report.preview_rows = Some(data.rows.len());
        if report.page == QueryReportPage::Messages {
            report.page = QueryReportPage::Preview;
        }
        self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.query_plan = false;
            delegate.data = data;
            grid.refresh(cx);
        });
    }

    fn finish_execution(
        &mut self,
        execution: Execution,
        kind: DriverKind,
        explain: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.busy = false;
        let cancellation_error = self.error.then(|| self.message.clone());
        self.execution = execution;
        if self.execution.disconnected {
            self.connected = false;
            self.session = None;
            if let Some(chat) = &mut self.chat2db {
                chat.cancel();
            }
        }
        self.error = self.execution.error.is_some();
        let elapsed = self.execution.elapsed.as_millis();
        self.message = if self.execution.cancelled {
            format!(
                "已请求取消查询 · {elapsed} ms{}",
                self.execution
                    .error
                    .as_ref()
                    .map(|error| format!(" · {error}"))
                    .unwrap_or_default()
            )
        } else if let Some(error) = &self.execution.error {
            let status = if explain {
                tr("解释失败")
            } else {
                "执行失败"
            };
            format!("{status} · {elapsed} ms · {error}")
        } else {
            let status = if explain {
                tr("解释完成")
            } else {
                "执行完成"
            };
            format!("{status} · {elapsed} ms")
        };
        if let Some(error) = cancellation_error {
            self.error = true;
            self.message.push_str(&format!(" · 取消请求失败：{error}"));
        }
        let data = if let Some(report) = &mut self.query_report {
            report.finished = Some(chrono::Local::now());
            report.preview_rows = None;
            if report.page == QueryReportPage::Preview {
                report.page = QueryReportPage::Messages;
            }
            if explain && !self.execution.cancelled {
                report.plan = ExplainPlan::from_execution(kind, &self.execution, window, cx);
            }
            let result = if explain {
                report.plan.is_some().then_some(0)
            } else if self.execution.error.is_none() && !self.execution.cancelled {
                self.execution.results.len().checked_sub(1)
            } else {
                None
            };
            if report.page == QueryReportPage::Messages && result.is_some() {
                self.selected_result = result;
                report.page = QueryReportPage::Results;
            }
            if explain {
                report.plan.as_ref().map(|plan| plan.grid.clone())
            } else {
                self.selected_result
                    .map(|index| self.execution.results[index].clone())
            }
        } else {
            None
        }
        .unwrap_or_default();
        self.grid.update(cx, |grid, cx| {
            let delegate = grid.delegate_mut();
            delegate.query_plan = explain;
            delegate.data = data;
            grid.refresh(cx);
            if explain && grid.delegate().data.row_count > 0 {
                grid.horizontal_scroll_handle
                    .set_offset(point(px(0.), px(0.)));
                grid.scroll_to_row(0, cx);
            }
        });
    }
}

impl Workbench {
    pub(super) fn connect_database(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || connection.main.connected {
            return;
        }
        let password = connection.saved_password().to_owned();
        let (session, response) =
            match Session::connect(connection.profile.config.clone(), password.clone()) {
                Ok(value) => value,
                Err(error) => {
                    connection.main.message = format!("{error:#}");
                    connection.main.error = true;
                    cx.notify();
                    return;
                }
            };
        connection.password = password;
        connection.generation += 1;
        let generation = connection.generation;
        let id = connection.profile.id.clone();
        connection.main.session = Some(session);
        connection.main.busy = true;
        connection.main.message = "正在连接…".into();
        connection.main.error = false;
        connection.main.execution = Execution::default();
        connection.main.query_report = None;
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
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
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
    pub(in crate::ui) fn run_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.run_database_command(QueryAction::Run, window, cx);
    }

    pub(super) fn run_database_command(
        &mut self,
        action: QueryAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let kind = connection.profile.config.kind();
        let explain = matches!(action, QueryAction::Explain);
        if explain && !kind.supports_explain() {
            return;
        }
        if kind == DriverKind::Mongodb {
            let database = query
                .map(|i| connection.drafts[&i].database.clone())
                .unwrap_or_else(|| connection.profile.config.database());
            if connection.browse.changing_database(&database) {
                return;
            }
        }
        let id = connection.profile.id.clone();
        let generation = connection.generation;
        let database = query.map(|query| &connection.drafts[&query]).map_or_else(
            || connection.profile.config.database(),
            |draft| {
                draft.schema.as_ref().map_or_else(
                    || draft.database.clone(),
                    |schema| format!("{}.{schema}", draft.database),
                )
            },
        );
        let profile = connection.profile.name.clone();
        let run_selection = matches!(
            kind,
            DriverKind::Mysql
                | DriverKind::Sqlite
                | DriverKind::Dameng
                | DriverKind::Oracle
                | DriverKind::SqlServer
        ) || (explain && kind == DriverKind::Postgres);
        let Some(pane) = connection.pane_mut(query) else {
            return;
        };
        if pane.working() || !pane.connected {
            return;
        }
        let Some(session) = &pane.session else { return };
        let (command, editor_command) = match action {
            QueryAction::RunGenerated(sql) => (sql, None),
            QueryAction::Run | QueryAction::Explain => {
                let editor = pane.editor.read(cx);
                let full = editor.value().to_string();
                let selection = run_selection.then(|| editor.selected_text().to_string());
                let command = selection
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| full.clone());
                (command, Some(full))
            }
        };
        let mut report = QueryReport::new(explain, profile, database, command.clone());
        pane.show_output = true;
        let response = if explain {
            session.explain(command).map(|response| (None, response))
        } else if matches!(
            kind,
            DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite
        ) {
            session
                .execute_with_preview(command)
                .map(|(preview, response)| (Some(preview), response))
        } else {
            session.execute(command).map(|response| (None, response))
        };
        let (preview, response) = match response {
            Ok(response) => response,
            Err(error) => {
                pane.message = format!("{error:#}");
                pane.error = true;
                report.finished = Some(chrono::Local::now());
                pane.selected_result = None;
                pane.execution = Execution {
                    error: Some(pane.message.clone()),
                    ..Default::default()
                };
                pane.query_report = Some(report);
                cx.notify();
                return;
            }
        };
        pane.busy = true;
        pane.message = if explain {
            tr("正在生成执行计划…")
        } else {
            "正在执行…"
        }
        .into();
        pane.error = false;
        pane.execution = Execution::default();
        pane.query_report = Some(report);
        pane.selected_result = None;
        let refresh_after_run = editor_command.is_some() && !explain;
        if let Some(command) = editor_command {
            match query {
                Some(i) => connection.drafts.get_mut(&i).unwrap().command = command,
                None => connection.profile.command = command,
            }
        }
        cx.spawn_in(window, async move |view, cx| {
            if let Some(preview) = preview
                && let Ok(data) = preview.await
            {
                let _ = view.update_in(cx, |this, _, cx| {
                    let Some(pane) = this
                        .database
                        .current_connection_mut(&id, generation)
                        .and_then(|connection| connection.pane_mut(query))
                    else {
                        return;
                    };
                    pane.show_preview(data, cx);
                    cx.notify();
                });
            }
            let result = response.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(connection) = this.database.current_connection_mut(&id, generation) else {
                    return;
                };
                let Some(pane) = connection.pane_mut(query) else {
                    return;
                };
                let execution = result.unwrap_or_else(|_| Execution {
                    error: Some("数据库后台线程意外退出，请重新连接".into()),
                    disconnected: true,
                    ..Default::default()
                });
                pane.finish_execution(execution, kind, explain, window, cx);
                let refresh = (refresh_after_run
                    && !pane.execution.cancelled
                    && pane.execution.error.is_none())
                .then(|| pane.refresh_catalog_after_run.clone())
                .flatten();
                if query.is_none()
                    && !pane.connected
                    && connection.browse.page == browser::DatabasePage::Query(None)
                {
                    connection.browse.page = browser::DatabasePage::Objects;
                }
                if let Some(folder) = refresh {
                    this.load_database_catalog(id.clone(), Some(folder), window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        if query.is_none() {
            self.persist(cx);
        }
        cx.notify();
    }
    pub(super) fn cancel_database(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        if let Some(report) = &mut pane.query_report {
            report.preview_rows = None;
            if report.page == QueryReportPage::Preview {
                report.page = QueryReportPage::Messages;
            }
        }
        pane.message = "正在请求取消查询…".into();
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("查询取消线程意外退出")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, _, cx| {
                if let Some(connection) = this.database.current_connection_mut(&id, generation) {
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
    pub(super) fn confirm_disconnect_database(
        &mut self,
        id: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if !connection.has_unsaved_queries(cx) {
            self.disconnect_database(id, cx);
            return;
        }
        let answer = dialogs::confirm(
            "关闭连接",
            "此连接有未保存的查询修改。关闭后会丢弃这些修改。",
            Some("继续编辑"),
            "丢弃并关闭",
            w,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(w, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ = view.update(cx, |this, cx| this.disconnect_database(&id, cx));
            }
        })
        .detach();
    }
    pub(super) fn disconnect_database(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if !connection.can_manage(cx) || !connection.main.connected {
            return;
        }
        connection.main.session = None;
        connection.main.connected = false;
        connection.main.tab_order = None;
        connection.generation += 1;
        connection.description.clear();
        connection.main.message = "已断开连接".into();
        connection.main.error = false;
        connection.query_tabs.clear();
        connection.drafts = connection.saved_queries.clone();
        connection.browse = browser::ConnectionBrowser::default();
        cx.notify();
    }
    pub(super) fn confirm_remove_database(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use gpui_kit::component::WindowExt;

        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &self.database.connections[index];
        if window.has_active_dialog(cx) || !connection.can_manage(cx) {
            return;
        }
        let answer = dialogs::confirm(
            format!("{} · {}", tr("删除连接"), connection.profile.name),
            tr(
                "将关闭此连接，并移除本地连接配置、密码、已保存的查询和草稿。服务器数据和本地数据库文件会保留。",
            ),
            Some("取消"),
            "删除连接",
            window,
            cx,
        );
        let id = id.to_owned();
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(true) {
                let _ =
                    view.update_in(cx, |this, window, cx| this.remove_database(&id, window, cx));
            }
        })
        .detach();
    }
    fn remove_database(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        if !self.database.connections[index].can_manage(cx) {
            return;
        }
        self.save_database_removal(BTreeSet::from([id.to_owned()]), None, window, cx);
    }

    pub(super) fn save_database_removal(
        &mut self,
        ids: BTreeSet<String>,
        group: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut snapshot = self.workspace_snapshot(self.api.snapshot());
        snapshot.database.remove_connections(&ids);
        if let Some(group) = &group {
            snapshot.database.groups.retain(|g| &g.id != group);
        }
        self.save_workspace(
            snapshot,
            WorkspaceWrite::Modal,
            window,
            cx,
            move |this, result, window, cx| {
                let saved = match result {
                    Ok(saved) => saved.database,
                    Err(error) => {
                        this.status_error = true;
                        this.status = format!("{}：{error:#}", tr("删除失败"));
                        return;
                    }
                };
                let db = &mut this.database;
                db.connections.retain(|c| !ids.contains(&c.profile.id));
                db.active = saved.active_connection;
                if let Some(group) = group {
                    db.groups = saved.groups;
                    db.search_collapsed_groups.remove(&group);
                    if db.selected_group.as_ref() == Some(&group) {
                        db.selected_group = None;
                    }
                }
                db.focus(window, cx);
                this.status_error = false;
                this.status.clear();
            },
        );
    }
}
