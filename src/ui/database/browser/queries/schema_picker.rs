use super::*;

pub(in crate::ui::database) struct QuerySchemaPicker {
    select: Entity<SelectState<SearchableVec<SharedString>>>,
    schemas: Vec<CatalogNamespace>,
    load: Option<Task<()>>,
    error: Option<String>,
    _selection: Subscription,
}

impl QuerySchemaPicker {
    pub(super) fn new(
        id: String,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Self {
        let select = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Vec::<SharedString>::new()),
                None,
                window,
                cx,
            )
            .searchable(true)
        });
        let selection = cx.subscribe_in(&select, window, move |wb, select, event, w, cx| {
            let SelectEvent::Confirm(Some(schema)) = event else {
                return;
            };
            let Some(index) = wb.database.connection_index(&id) else {
                return;
            };
            let c = &mut wb.database.connections[index];
            let Some(pane) = c.query_tabs.get_mut(&query) else {
                return;
            };
            let draft = c.queries.current.get_mut(&query).unwrap();
            if draft.schema.as_deref() == Some(schema.as_str()) {
                return;
            }
            if c.profile.config.kind() == DriverKind::Oracle {
                let previous = draft.schema.clone();
                if let Some(old) = &previous {
                    select.update(cx, |s, cx| s.set_selected_value(&old.clone().into(), w, cx));
                }
                if pane.working() || !pane.connected {
                    return;
                }
                let Some(session) = &pane.session else { return };
                let command = format!(
                    "ALTER SESSION SET CURRENT_SCHEMA = {}",
                    devkit::database::catalog::quote_identifier(DriverKind::Oracle, schema)
                );
                let reply = match session.execute(command) {
                    Ok(reply) => reply,
                    Err(error) => {
                        pane.error = true;
                        pane.message = format!("{error:#}");
                        cx.notify();
                        return;
                    }
                };
                pane.busy = true;
                let schema = schema.to_string();
                let token = pane.editor.entity_id();
                let id = id.clone();
                let select = select.clone();
                cx.spawn_in(w, async move |view, cx| {
                    let result = reply.await;
                    let _ = view.update_in(cx, |wb, w, cx| {
                        let Some(index) = wb.database.connection_index(&id) else {
                            return;
                        };
                        let c = &mut wb.database.connections[index];
                        let Some(pane) = c
                            .query_tabs
                            .get_mut(&query)
                            .filter(|p| p.editor.entity_id() == token)
                        else {
                            return;
                        };
                        pane.busy = false;
                        match result {
                            Ok(r) if r.error.is_none() && !r.disconnected => {
                                c.queries.current.get_mut(&query).unwrap().schema =
                                    Some(schema.clone());
                                select.update(cx, |s, cx| {
                                    s.set_selected_value(&schema.into(), w, cx)
                                });
                                pane.editor
                                    .update(cx, |e, cx| e.dismiss_completion_overlay(cx));
                                if let Some(chat) = &mut pane.chat2db {
                                    chat.reset_scope(w, cx);
                                }
                                pane.error = false;
                                pane.message = "已切换模式".into();
                            }
                            failure => {
                                let disconnected =
                                    failure.as_ref().map_or(true, |r| r.disconnected);
                                if disconnected {
                                    pane.connected = false;
                                    pane.session = None;
                                }
                                pane.error = true;
                                pane.message = failure
                                    .ok()
                                    .and_then(|r| r.error)
                                    .unwrap_or_else(|| "查询连接已关闭".into());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
                cx.notify();
                return;
            }
            draft.schema = Some(schema.to_string());
            pane.editor
                .update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
            if let Some(chat) = &mut pane.chat2db {
                chat.reset_scope(w, cx);
            }
            cx.notify();
        });
        Self {
            select,
            schemas: Vec::new(),
            load: None,
            error: None,
            _selection: selection,
        }
    }

    fn set_choices(
        &mut self,
        items: Vec<CatalogNamespace>,
        show_system: bool,
        active: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.load = None;
        self.error = None;
        self.schemas = items;
        self.apply_visibility(show_system, active, window, cx);
    }

    fn apply_visibility(
        &self,
        show_system: bool,
        active: Option<&str>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let items: Vec<_> = self
            .schemas
            .iter()
            .filter(|s| show_system || !s.system)
            .map(|s| SharedString::from(s.name.clone()))
            .collect();
        self.select.update(cx, |state, cx| {
            state.set_items(SearchableVec::new(items), window, cx);
            if let Some(active) = active {
                state.set_selected_value(&active.to_owned().into(), window, cx);
            }
        });
    }

    pub(super) fn control(
        &self,
        query: usize,
        schema: Option<&str>,
        enabled: bool,
        kind: DriverKind,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        if let Some(error) = &self.error {
            return Button::new("query-schema-retry")
                .small()
                .label(tr("重新加载模式"))
                .tooltip(error.clone())
                .disabled(!enabled)
                .on_click(cx.listener(move |wb, _, w, cx| {
                    if let Some(index) = wb.database.index() {
                        wb.database.connections[index].load_query_schemas(query, w, cx);
                        cx.notify();
                    }
                }))
                .into_any_element();
        }
        div()
            .id("query-schema-picker")
            .test_support()
            .w(px(150.))
            .min_w_0()
            .tooltip(move |w, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tr(if kind == DriverKind::Oracle {
                    "切换当前查询会话和查询保存的模式"
                } else {
                    "选择查询保存的模式。访问其他模式的对象时，请使用 [模式].[对象]。"
                }))
                .build(w, cx)
            })
            .child(
                Select::new(&self.select)
                    .menu_width(px(240.))
                    .small()
                    .h(px(24.))
                    .accessibility_label(tr("选择模式"))
                    .placeholder(schema.unwrap_or(tr("选择模式")).to_owned())
                    .search_placeholder(tr("搜索模式"))
                    .disabled(!enabled || self.load.is_some()),
            )
            .into_any_element()
    }
}

impl DatabaseConnection {
    fn cached_query_schemas(&self, database: &str) -> Option<Vec<CatalogNamespace>> {
        let node = self
            .browse
            .catalog
            .find(&Object::Database(database.into()))?;
        node.loaded.then(|| {
            node.children
                .iter()
                .filter_map(|child| match &child.object {
                    Object::Schema { name, .. } => Some(CatalogNamespace {
                        name: name.clone(),
                        system: child.system,
                        can_open: child.can_open,
                    }),
                    _ => None,
                })
                .collect()
        })
    }

    pub(in crate::ui::database::browser) fn sync_schema_pickers(
        &mut self,
        database: &str,
        w: &mut Window,
        cx: &mut App,
    ) {
        let show_system = self.shows_system_objects();
        if let Some(items) = self.cached_query_schemas(database) {
            for (query, pane) in &mut self.query_tabs {
                let draft = &self.queries.current[query];
                if draft.database == database
                    && let Some(picker) = &mut pane.schema_picker
                {
                    picker.set_choices(items.clone(), show_system, draft.schema.as_deref(), w, cx);
                }
            }
        }
    }

    pub(in crate::ui::database::browser) fn refresh_schema_visibility(
        &self,
        w: &mut Window,
        cx: &mut App,
    ) {
        let show_system = self.shows_system_objects();
        for (query, pane) in &self.query_tabs {
            if let Some(picker) = &pane.schema_picker {
                picker.apply_visibility(
                    show_system,
                    self.queries.current[query].schema.as_deref(),
                    w,
                    cx,
                );
            }
            pane.editor
                .update(cx, |editor, cx| editor.dismiss_completion_overlay(cx));
        }
    }

    pub(super) fn load_query_schemas(
        &mut self,
        query: usize,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let draft = &self.queries.current[&query];
        let cached = self.cached_query_schemas(&draft.database);
        let show_system = self.shows_system_objects();
        let Some(picker) = self
            .query_tabs
            .get_mut(&query)
            .and_then(|pane| pane.schema_picker.as_mut())
        else {
            return;
        };
        if let Some(items) = cached {
            picker.set_choices(items, show_system, draft.schema.as_deref(), window, cx);
            return;
        }
        picker.set_choices(Vec::new(), show_system, None, window, cx);

        // A database selected in the query toolbar may still be closed in the tree.
        let database = draft.database.clone();
        let response = self
            .browse
            .session
            .as_ref()
            .context("数据库浏览会话已关闭")
            .and_then(|browser| {
                browser.load(BrowseRequest::Namespaces {
                    database: Some(database.clone()),
                })
            });
        let id = self.profile.id.clone();
        let generation = self.generation;
        picker.load = Some(cx.spawn_in(window, async move |view, cx| {
            let items = async {
                match response?.await.context("数据库浏览线程意外退出")?? {
                    BrowseReply::Namespaces(items) => Ok(items),
                    _ => anyhow::bail!("数据库目录返回了不匹配的结果"),
                }
            }
            .await;
            let _ = view.update_in(cx, |wb, window, cx| {
                let Some(index) = wb.database.connection_index(&id) else {
                    return;
                };
                let c = &mut wb.database.connections[index];
                let show_system = c.shows_system_objects();
                if c.generation != generation {
                    return;
                }
                let Some(draft) = c
                    .queries
                    .current
                    .get(&query)
                    .filter(|d| d.database == database)
                else {
                    return;
                };
                let Some(picker) = c
                    .query_tabs
                    .get_mut(&query)
                    .and_then(|pane| pane.schema_picker.as_mut())
                else {
                    return;
                };
                match items {
                    Ok(items) => {
                        picker.set_choices(items, show_system, draft.schema.as_deref(), window, cx)
                    }
                    Err(error) => {
                        picker.load = None;
                        picker.error = Some(format!("{error:#}"));
                    }
                }
                cx.notify();
            });
        }));
    }
}
