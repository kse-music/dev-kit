use super::*;
use devkit::database::catalog::PgCatalogChange;
use gpui_kit::component::WindowExt;

impl Object {
    pub(super) fn pg_tables(database: &str, schema: &str) -> Self {
        Self::PgFolder {
            database: database.into(),
            schema: schema.into(),
            section: Section::Tables,
        }
    }
}

pub(super) fn schema_nodes(database: &str, names: Vec<String>) -> Vec<Node> {
    names
        .into_iter()
        .map(|name| {
            Node::new(Object::Schema {
                database: database.into(),
                name,
            })
        })
        .collect()
}

impl DatabaseConnection {
    pub(super) fn pg_schema_nodes(
        &self,
        database: &str,
        schema: &str,
        tables: Vec<Node>,
    ) -> Vec<Node> {
        let mut table_folder = Node::new(Object::pg_tables(database, schema));
        table_folder.loaded = true;
        table_folder.children = tables;
        let mut nodes = vec![table_folder];
        let sections: &[Section] = match self.profile.config.kind() {
            DriverKind::SqlServer => &[Section::Views, Section::Functions, Section::Queries],
            _ => &[
                Section::Views,
                Section::MaterializedViews,
                Section::Functions,
                Section::Queries,
            ],
        };
        for section in sections.iter().cloned() {
            let mut node = Node::new(Object::PgFolder {
                database: database.into(),
                schema: schema.into(),
                section: section.clone(),
            });
            if section == Section::Queries {
                node.loaded = true;
                node.children = self.saved_query_nodes(&node.object);
            }
            nodes.push(node);
        }
        nodes
    }

    pub(super) fn is_pg_relation(&self, table: &TableRef) -> bool {
        matches!(
            self.profile.config.kind(),
            DriverKind::Postgres | DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
        ) && [Section::Views, Section::MaterializedViews]
            .into_iter()
            .any(|section| {
                self.browse
                    .catalog
                    .find(&Object::PgRelation {
                        table: table.clone(),
                        section,
                    })
                    .is_some()
            })
    }
}

impl DatabaseView<'_> {
    pub(super) fn pg_object_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        node: &Node,
        tree: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let id = connection.profile.id.clone();
        let selection_id = id.clone();
        let selection = node.object.clone();
        let object = node.object.clone();
        let loaded = node.loaded;
        let node_id = node.id;
        let loading = node.loading;
        let generation = connection.generation;
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if tree {
                    this.database_actions().select_database_object(
                        selection_id.clone(),
                        selection.clone(),
                        false,
                        window,
                        cx,
                    );
                } else if let Some(index) = this.database.connection_index(&selection_id) {
                    this.database.connections[index].browse.catalog.list_selection =
                        Some(selection.clone());
                    this.database.objects_focus.focus(window, cx);
                    cx.notify();
                }
            }),
        )
        .context_menu(move |mut menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let this = entity.read(cx);
            let Some(index) = this.database.connection_index(&id) else {
                return menu;
            };
            let connection = &this.database.connections[index];
            if connection.generation != generation || !connection.main.connected {
                return menu;
            }
            if connection.profile.config.kind() == DriverKind::SqlServer
                && matches!(&object, Object::PgFolder { section, .. } if *section != Section::Queries)
            {
                return menu
                    .item(connection.catalog_list_refresh_item(&view, Some(object.clone())));
            }
            match &object {
                Object::CatalogItem {
                    database,
                    section,
                    procedure,
                    name,
                } => {
                    return connection
                        .mysql_item_menu(&view, menu, database, section, *procedure, name);
                }
                Object::PgRelation { table, .. } => {
                    let target = TableTarget::new(connection, table);
                    let open_target = target.clone();
                    menu = menu.item(tree_menu_item(
                        &view,
                        "打开视图",
                        assets::IconName::FolderOpen,
                        move |this, window, cx| {
                            if open_target.connection(&this.database).is_some() {
                                this.database.select_connection(&open_target.connection);
                                this.database_actions().open_database_table(
                                    open_target.connection.clone(),
                                    open_target.table.clone(),
                                    window,
                                    cx,
                                );
                            }
                        },
                    ));
                    if connection.profile.config.kind() == DriverKind::SqlServer {
                        return menu;
                    }
                    for (label, icon, design) in [
                        ("设计视图", assets::IconName::SquarePen, true),
                        ("查看视图定义", assets::IconName::FileCode, false),
                    ] {
                        let (id, item) = (id.clone(), object.clone());
                        menu = menu.item(tree_menu_item(&view, label, icon, move |wb, w, cx| {
                            wb.database_actions().catalog_definition(&id, item.clone(), design, w, cx)
                        }));
                    }
                    let (id, item) = (id.clone(), object.clone());
                    menu = menu.item(tree_menu_item(
                        &view,
                        "删除视图",
                        assets::IconName::Trash,
                        move |wb, w, cx| wb.database_actions().confirm_drop_catalog_object(&id, item.clone(), w, cx),
                    ));
                    return target.sql_view_export_item(&view, menu, connection);
                }
                Object::PgFunction { .. } => {
                    let (inspect, item) = (id.clone(), object.clone());
                    menu = menu.item(tree_menu_item(
                        &view,
                        "查看函数定义",
                        assets::IconName::FileCode,
                        move |this, window, cx| {
                            this.database_actions().catalog_definition(&inspect, item.clone(), false, window, cx);
                        },
                    ));
                    if connection.profile.config.kind() == DriverKind::SqlServer {
                        return menu;
                    }
                    let (edit, item) = (id.clone(), object.clone());
                    menu = menu.item(tree_menu_item(
                        &view,
                        "设计函数",
                        assets::IconName::SquarePen,
                        move |wb, w, cx| wb.database_actions().catalog_definition(&edit, item.clone(), true, w, cx),
                    ));
                    let (run, item) = (id.clone(), object.clone());
                    menu = menu.item(tree_menu_item(
                        &view,
                        "运行函数",
                        assets::IconName::Play,
                        move |wb, w, cx| wb.database_actions().run_pg_routine(&run, item.clone(), w, cx),
                    ));
                    let (remove, item) = (id.clone(), object.clone());
                    return menu.item(tree_menu_item(
                        &view,
                        "删除函数",
                        assets::IconName::Trash,
                        move |wb, w, cx| {
                            wb.database_actions().confirm_drop_catalog_object(&remove, item.clone(), w, cx)
                        },
                    ));
                }
                Object::Schema { database, name } => {
                    let open_id = id.clone();
                    menu = menu.item(
                        tree_menu_item(
                            &view,
                            if loaded {
                                "关闭模式"
                            } else {
                                "打开模式"
                            },
                            assets::IconName::FolderOpen,
                            move |this, window, cx| {
                                this.database_actions().set_database_open(&open_id, node_id, !loaded, window, cx)
                            },
                        )
                        .disabled(loading),
                    );
                    menu = menu.item(connection.pg_query_item(&view, database, name));
                    menu = menu.item(connection.data_transfer_item(&view, Some(&TableRef {
                        database: database.clone(),
                        schema: Some(name.clone()),
                        name: String::new(),
                    })));
                    if connection.profile.config.kind() == DriverKind::SqlServer {
                        return menu.item(
                            connection.catalog_list_refresh_item(&view, Some(object.clone())),
                        );
                    }
                    menu = menu.item(DatabaseConnection::new_table_item(
                        &view,
                        id.clone(),
                        generation,
                        object.clone(),
                    ));
                    if connection.profile.config.kind() != DriverKind::Oracle {
                        menu = connection.pg_catalog_menu(&view, menu, Some(database), Some(name), cx);
                    }
                }
                Object::PgFolder {
                    database,
                    schema,
                    section: Section::Queries,
                } => {
                    return menu.item(connection.pg_query_item(&view, database, schema));
                }
                Object::Folder {
                    section: Section::Tables,
                    ..
                }
                | Object::PgFolder {
                    section: Section::Tables,
                    ..
                } => {
                    menu = menu.item(DatabaseConnection::new_table_item(
                        &view,
                        id.clone(),
                        generation,
                        object.clone(),
                    ));
                }
                Object::Folder { database, section } => {
                    if let Some(class) = CatalogClass::from_section(section) {
                        menu =
                            menu.item(connection.catalog_create_item(&view, database, None, class));
                    }
                }
                Object::PgFolder {
                    database,
                    schema,
                    section,
                } => {
                    if let Some(class) = CatalogClass::from_section(section) {
                        menu = menu.item(connection.catalog_create_item(
                            &view,
                            database,
                            Some(schema),
                            class,
                        ));
                    }
                }
                _ => {}
            }
            menu.item(connection.catalog_list_refresh_item(&view, Some(object.clone())))
        })
        .into_any_element()
    }
}

impl DatabaseActions<'_> {
    pub(super) fn show_object_definition(
        &mut self,
        id: &str,
        title: &str,
        request: BrowseRequest,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let title = title.to_owned();
        self.load_object_sql(id, request, window, cx, move |_, sql, window, cx| {
            let editor = cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("sql")
                    .default_value(sql)
            });
            dialogs::open(
                window,
                cx,
                dialogs::EDITOR,
                title.clone(),
                move |dialog, window, _| {
                    dialog.child(
                        dialogs::body().child(
                            div()
                                .id("pg-function-definition")
                                .test_support()
                                .h(dialogs::editor_height(window))
                                .child(Editor::new(&editor).readonly(true).size_full()),
                        ),
                    )
                },
            );
        });
    }

    pub(super) fn load_object_sql(
        &mut self,
        id: &str,
        request: BrowseRequest,
        window: &mut Window,
        cx: &mut Context<Workbench>,
        complete: impl FnOnce(&mut Workbench, String, &mut Window, &mut Context<Workbench>) + 'static,
    ) {
        self.load_catalog_definition(
            id,
            request,
            window,
            cx,
            |reply| match reply {
                BrowseReply::Definition(sql) => Ok(sql),
                _ => anyhow::bail!("浏览会话返回了不匹配的对象定义"),
            },
            complete,
        );
    }

    pub(super) fn load_catalog_definition<T: 'static>(
        &mut self,
        id: &str,
        request: BrowseRequest,
        window: &mut Window,
        cx: &mut Context<Workbench>,
        decode: impl FnOnce(BrowseReply) -> anyhow::Result<T> + 'static,
        complete: impl FnOnce(&mut Workbench, T, &mut Window, &mut Context<Workbench>) + 'static,
    ) {
        let Some(index) = self.database.connection_index(id) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        if connection.browse.operations.routine_loading {
            return;
        }
        let Some(browser) = connection.browse.session.as_ref() else {
            return;
        };
        let response = browser.load(request);
        let response = match response {
            Ok(response) => response,
            Err(error) => {
                self.status.message = format!("{error:#}");
                self.status.error = true;
                cx.notify();
                return;
            }
        };
        let id = id.to_owned();
        let generation = connection.generation;
        connection.browse.operations.routine_loading = true;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("读取对象定义时浏览会话退出")
                .and_then(|r| r)
                .and_then(decode);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.database.connection_index(&id) else {
                    return;
                };
                let connection = &mut this.database.connections[index];
                if connection.generation != generation {
                    return;
                }
                connection.browse.operations.routine_loading = false;
                if this.database.active.as_ref() != Some(&id) {
                    cx.notify();
                    return;
                }
                let definition = match result {
                    Ok(definition) => definition,
                    Err(error) => {
                        this.status.message = format!("{error:#}");
                        this.status.error = true;
                        cx.notify();
                        return;
                    }
                };
                complete(this, definition, window, cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;

impl DatabaseConnection {
    pub(super) fn pg_database_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        database: &str,
        cx: &App,
    ) -> PopupMenu {
        let menu = self.pg_catalog_menu(view, menu, None, Some(database), cx);
        let menu = self.pg_catalog_menu(view, menu, Some(database), None, cx);
        menu.item(self.sql_script_item(view, Some(database)))
            .item(self.catalog_refresh_item(view, Some(database)))
    }
    pub(super) fn pg_catalog_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        database: Option<&str>,
        name: Option<&str>,
        cx: &App,
    ) -> PopupMenu {
        let target = PgCatalogTarget {
            connection: self.profile.id.clone(),
            generation: self.generation,
            database: database.map(str::to_owned),
        };
        let (create, rename, drop) =
            if database.is_some() || self.profile.config.kind() == DriverKind::Dameng {
                ("新建模式…", "重命名模式…", "删除模式")
            } else {
                ("新建数据库…", "重命名数据库…", "删除数据库")
            };
        let create_target = target.clone();
        let mut menu = menu.separator().item(
            tree_menu_item(
                view,
                create,
                assets::IconName::FilePlus,
                move |this, window, cx| {
                    this.database_actions().pg_catalog_name(
                        create_target.clone(),
                        None,
                        create,
                        window,
                        cx,
                    );
                },
            )
            .disabled(
                !target.can_change(self, None, cx)
                    || database.is_some_and(|db| !self.catalog_scope_ready(Some(db))),
            ),
        );
        if let Some(name) = name {
            let disabled = !target.can_change(self, Some(name), cx);
            let can_rename = self.profile.config.kind() != DriverKind::Dameng;
            let rename_target = target.clone();
            let old = name.to_owned();
            let name = name.to_owned();
            if can_rename {
                menu = menu.item(
                    tree_menu_item(
                        view,
                        rename,
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.database_actions().pg_catalog_name(
                                rename_target.clone(),
                                Some(old.clone()),
                                rename,
                                window,
                                cx,
                            );
                        },
                    )
                    .disabled(disabled),
                );
            }
            menu = menu.item(
                tree_menu_item(
                    view,
                    drop,
                    assets::IconName::Trash,
                    move |this, window, cx| {
                        this.database_actions().confirm_pg_drop(
                            target.clone(),
                            name.clone(),
                            drop,
                            window,
                            cx,
                        );
                    },
                )
                .disabled(disabled),
            );
        }
        menu
    }

    fn pg_query_item(
        &self,
        view: &WeakEntity<Workbench>,
        database: &str,
        schema: &str,
    ) -> PopupMenuItem {
        let (id, database, schema) = (
            self.profile.id.clone(),
            database.to_owned(),
            schema.to_owned(),
        );
        tree_menu_item(
            view,
            "新建查询",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                this.database_actions().new_database_query(
                    &id,
                    &database,
                    Some(&schema),
                    window,
                    cx,
                );
            },
        )
    }
}

#[derive(Clone)]
struct PgCatalogTarget {
    connection: String,
    generation: u64,
    database: Option<String>,
}

impl PgCatalogTarget {
    fn can_change(&self, connection: &DatabaseConnection, name: Option<&str>, cx: &App) -> bool {
        connection.main.connected
            && matches!(connection.profile.config.kind(),DriverKind::Postgres | DriverKind::Dameng)
            && connection.generation == self.generation
            && connection.can_manage(cx)
            && name.is_none_or(|name| {
                let matches = |database: &str, schema: Option<&str>| match &self.database {
                    Some(db) => database == db && schema == Some(name),
                    None => database == name,
                };
                (connection.profile.config.kind()!=DriverKind::Dameng || (name!="SYS" && !matches!(&connection.profile.config, ConnectionConfig::Dameng { server, .. } if name.eq_ignore_ascii_case(&server.user)))) && (self.database.is_some() || connection.profile.config.database() != name)
                    && !connection.browse.tabs.tables.iter().any(|table| {
                        matches(&table.object.database, table.object.schema.as_deref())
                    })
                    && !connection
                        .browse
                        .tabs.designs
                        .values()
                        .any(|design| matches(&design.database, design.schema(cx).as_deref()))
                    && !connection.browse.tabs.catalog_editors.values().any(|editor| {
                        matches(&editor.table.database, editor.table.schema.as_deref())
                    })
                    && !connection.query_tabs.keys().any(|index| {
                        let draft = &connection.queries.current[index];
                        matches(&draft.database, draft.schema.as_deref())
                    })
            })
    }
}

impl DatabaseActions<'_> {
    fn pg_catalog_name(
        &mut self,
        target: PgCatalogTarget,
        old: Option<String>,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let max_bytes = if self
            .database
            .connection_index(&target.connection)
            .is_some_and(|i| {
                self.database.connections[i].profile.config.kind() == DriverKind::Dameng
            }) {
            128
        } else {
            63
        };
        let initial = old.clone().unwrap_or_default();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(initial)
                .placeholder(tr("名称"))
        });
        let view = cx.entity().downgrade();
        let title = label.trim_end_matches('…');
        let first = std::cell::Cell::new(true);
        let error = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |input, cx| {
                    input.focus(window, cx);
                    input.select_all(window, cx);
                });
            }
            let input_state = input.clone();
            let target = target.clone();
            let old = old.clone();
            let view = view.clone();
            let message = error.borrow().clone();
            let validation = error.clone();
            dialog
                .title(title)
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text("保存")
                .child(
                    div()
                        .id("pg-catalog-name")
                        .test_support()
                        .child(Input::new(&input)),
                )
                .when(!message.is_empty(), |dialog| dialog.child(message))
                .on_ok(move |_, window, cx| {
                    let name = input_state.read(cx).value().to_string();
                    if name.trim().is_empty() || name.len() > max_bytes || name.contains('\0') {
                        *validation.borrow_mut() =
                            format!("请输入有效名称，最多 {max_bytes} 个 UTF-8 字节");
                        window.refresh();
                        return false;
                    }
                    if old.as_ref() == Some(&name) {
                        return true;
                    }
                    let change = match old.clone() {
                        Some(old) => PgCatalogChange::Rename {
                            name: old,
                            new_name: name,
                        },
                        None => PgCatalogChange::Create { name },
                    };
                    let _ = view.update(cx, |this, cx| {
                        this.database_actions().run_pg_change(
                            target.clone(),
                            change,
                            title,
                            window,
                            cx,
                        )
                    });
                    true
                })
        });
    }

    fn confirm_pg_drop(
        &mut self,
        target: PgCatalogTarget,
        name: String,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(&target.connection) else {
            return;
        };
        let connection = &self.database.connections[index];
        if !target.can_change(connection, Some(&name), cx) {
            return;
        }
        let detail = if connection.profile.config.kind() == DriverKind::Dameng {
            "只可删除空模式。"
        } else if target.database.is_some() {
            "模式有依赖对象时，服务器将拒绝删除。"
        } else {
            "将永久删除该数据库及其中的所有对象和记录。"
        };
        let answer = super::super::dialogs::confirm(label, detail, Some("取消"), label, window, cx);
        cx.spawn_in(window, async move |view, cx| {
            if answer.await.unwrap_or(false) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.database_actions().run_pg_change(
                        target,
                        PgCatalogChange::Drop { name },
                        label,
                        window,
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    fn run_pg_change(
        &mut self,
        target: PgCatalogTarget,
        change: PgCatalogChange,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.connection_index(&target.connection) else {
            return;
        };
        let connection = &mut self.database.connections[index];
        let existing = match &change {
            PgCatalogChange::Create { .. } => None,
            PgCatalogChange::Rename { name, .. } | PgCatalogChange::Drop { name } => {
                Some(name.as_str())
            }
        };
        if !target.can_change(connection, existing, cx) {
            self.status.message = "请等待当前操作结束，或关闭目标的表、设计和查询页签后重试".into();
            self.status.error = true;
            cx.notify();
            return;
        }
        let Some(browser) = &connection.browse.session else {
            return;
        };
        let response = match browser.load(BrowseRequest::PgChange {
            database: target.database.clone(),
            change: change.clone(),
        }) {
            Ok(response) => response,
            Err(error) => {
                self.status.message = format!("{error:#}");
                self.status.error = true;
                cx.notify();
                return;
            }
        };
        connection.browse.operations.changing_table = Some(TableRef {
            database: target
                .database
                .clone()
                .or_else(|| existing.map(str::to_owned))
                .unwrap_or_else(|| connection.profile.config.database()),
            schema: None,
            name: String::new(),
        });
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("浏览会话退出，操作结果未确认，请刷新目录核对")
                .and_then(|result| result);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.database.connection_index(&target.connection) else {
                    return;
                };
                let connection = &mut this.database.connections[index];
                if connection.generation != target.generation {
                    return;
                }
                connection.browse.operations.changing_table = None;
                match result {
                    Ok(BrowseReply::TableChanged) => {
                        this.status.message = format!("{label}成功");
                        this.status.error = false;
                        if let PgCatalogChange::Rename { name, new_name } = &change {
                            let mut changed_queries = BTreeSet::new();
                            for draft in connection
                                .queries
                                .current
                                .values_mut()
                                .chain(connection.queries.saved.values_mut())
                            {
                                match &target.database {
                                    Some(database)
                                        if &draft.database == database
                                            && draft.schema.as_ref() == Some(name) =>
                                    {
                                        draft.schema = Some(new_name.clone());
                                        changed_queries.insert(draft.id);
                                    }
                                    None if &draft.database == name => {
                                        draft.database = new_name.clone();
                                        changed_queries.insert(draft.id);
                                    }
                                    _ => {}
                                }
                            }
                            for query in changed_queries {
                                if let Some(chat) = connection
                                    .query_tabs
                                    .get_mut(&query)
                                    .and_then(|pane| pane.chat2db.as_mut())
                                {
                                    chat.reset_scope(window, cx);
                                }
                            }
                            if target.database.is_none() {
                                let queries = Object::connection_queries();
                                let children = connection.saved_query_nodes(&queries);
                                if let Some(folder) = connection.browse.catalog.find_mut(&queries) {
                                    folder.children = children;
                                }
                            }
                            this.persist(cx);
                        }
                        this.database_actions().load_database_catalog(
                            target.connection,
                            target.database.map(Object::Database),
                            window,
                            cx,
                        );
                    }
                    result => {
                        let error = result
                            .err()
                            .map_or_else(|| "返回结果不匹配".into(), |error| format!("{error:#}"));
                        this.status.message = format!("{label}失败：{error}");
                        this.status.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
