#[cfg(test)]
mod tests;

use super::*;
use devkit::database::catalog::TableChange;
use gpui_kit::component::WindowExt;

pub(super) struct TableRename {
    table: TableRef,
    name: Entity<InputState>,
    _subscription: Subscription,
}

#[derive(Clone)]
pub(super) struct TableTarget {
    pub(super) connection: String,
    pub(super) generation: u64,
    pub(super) table: TableRef,
}

impl TableTarget {
    pub(super) fn new(connection: &DatabaseConnection, table: &TableRef) -> Self {
        Self {
            connection: connection.profile.id.clone(),
            generation: connection.generation,
            table: table.clone(),
        }
    }
    pub(super) fn connection<'a>(
        &self,
        database: &'a DatabaseState,
    ) -> Option<&'a DatabaseConnection> {
        let connection = &database.connections[database.connection_index(&self.connection)?];
        (connection.main.connected && connection.generation == self.generation)
            .then_some(connection)
    }
    pub(super) fn can_change(&self, connection: &DatabaseConnection) -> bool {
        self.available(connection, false)
    }
    pub(super) fn available(&self, connection: &DatabaseConnection, saving_design: bool) -> bool {
        connection.browse.changing_table.is_none()
            && !connection.browse.loading
            && !connection.browse.nodes.iter().any(Node::loading)
            && !connection.browse.tables.iter().any(|t| {
                t.object == self.table
                    && (t.busy
                        || t.data_pending()
                        || t.transaction.is_some()
                        || (!saving_design && t.design_dirty()))
            })
    }
    pub(super) fn with_menu(
        self,
        row: impl ContextMenuExt + IntoElement + 'static,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let target = self.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if target.connection(&this.database).is_none() {
                    return;
                }
                let object = Object::Table(target.table.clone());
                this.database.objects_focus.focus(window, cx);
                if let Some(index) = this.database.connection_index(&target.connection) {
                    let browse = &mut this.database.connections[index].browse;
                    browse.rename = None;
                    browse.list_selection = Some(object);
                    cx.notify();
                }
            }),
        )
        .context_menu(move |menu, window, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = self.connection(&entity.read(cx).database) else {
                return menu;
            };
            let kind = connection.profile.config.kind();
            let sql = connection.table_designer_available(&self.table);
            let ready = connection.catalog_scope_ready(Some(&self.table.database))
                && connection.can_manage(cx);
            let writable = self.can_change(connection);
            let mongo = kind == DriverKind::Mongodb;
            let mongo_view = mongo && connection.mongo_is_view(&self.table);
            if mongo && !mongo_view {
                return self.mongo_regular_collection_menu(&view, &entity, menu, window, cx);
            }
            let open = match kind {
                DriverKind::Mongodb if mongo_view => "打开视图",
                DriverKind::Mongodb => "打开集合",
                DriverKind::Redis => "打开键列表",
                DriverKind::Elasticsearch => "打开索引",
                _ => "打开表",
            };
            let mut menu = menu;
            for (label, icon, mode) in [
                (open, assets::IconName::FolderOpen, TableMode::Data),
                (
                    if sql { "设计表" } else { "查看结构" },
                    assets::IconName::TableProperties,
                    TableMode::Structure,
                ),
            ] {
                if kind == DriverKind::Elasticsearch && mode == TableMode::Structure {
                    continue;
                }
                let target = self.clone();
                menu = menu.item(tree_menu_item(
                    &view,
                    label,
                    icon,
                    move |this, window, cx| {
                        if target.connection(&this.database).is_some() {
                            this.database.active = Some(target.connection.clone());
                            this.database_actions().open_database_table_mode(
                                target.connection.clone(),
                                target.table.clone(),
                                mode,
                                window,
                                cx,
                            );
                        }
                    },
                ));
            }
            if sql {
                let disabled = !writable;
                let target = self.clone();
                menu = menu.separator().item(
                    tree_menu_item(
                        &view,
                        "重命名表",
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.database_actions()
                                .start_table_rename(target.clone(), window, cx)
                        },
                    )
                    .action(Box::new(RenameDatabaseTable))
                    .disabled(disabled),
                );
                let changes = [
                    (
                        sql.then_some(TableChange::DeleteRows),
                        assets::IconName::Eraser,
                    ),
                    (
                        matches!(
                            kind,
                            DriverKind::Mysql
                                | DriverKind::Postgres
                                | DriverKind::Oracle
                                | DriverKind::Dameng
                        )
                        .then_some(TableChange::Truncate),
                        assets::IconName::Eraser,
                    ),
                    (Some(TableChange::Drop), assets::IconName::Trash),
                ];
                for (change, icon) in changes
                    .into_iter()
                    .filter_map(|(change, icon)| change.map(|change| (change, icon)))
                {
                    let target = self.clone();
                    let delete = change == TableChange::Drop;
                    menu = menu.item(
                        tree_menu_item(
                            &view,
                            action_label(kind, &change),
                            icon,
                            move |this, window, cx| {
                                this.database_actions().prompt_table_change(
                                    target.clone(),
                                    change.clone(),
                                    window,
                                    cx,
                                );
                            },
                        )
                        .when(delete, |item| item.action(Box::new(DeleteDatabaseTable)))
                        .disabled(disabled),
                    );
                }
            }
            if mongo {
                menu = self.mongo_view_menu(&view, connection, menu);
            }
            if sql {
                menu = self.transfer_menu(&view, connection, menu).separator();
            }
            if kind == DriverKind::Sqlite {
                menu = connection.sqlite_section_actions(&view, menu, &Section::Tables);
            } else if kind.has_table_designer() {
                let folder = match &self.table.schema {
                    Some(schema) => Object::pg_tables(&self.table.database, schema),
                    None => Object::Folder {
                        database: self.table.database.clone(),
                        section: Section::Tables,
                    },
                };
                let refresh = connection.catalog_list_refresh_item(&view, Some(folder.clone()));
                menu = menu
                    .item(DatabaseConnection::new_table_item(
                        &view,
                        self.connection.clone(),
                        self.generation,
                        folder,
                    ))
                    .item(refresh);
            }
            if sql || mongo {
                let copy_view = view.clone();
                let copy_target = self.clone();
                let disabled =
                    !writable || (mongo && !connection.mongo_collection_can_change(&self.table));
                menu = menu.submenu(
                    if mongo { "复制集合" } else { "复制表" },
                    window,
                    cx,
                    move |mut menu, _, _| {
                        for (only_structure, label) in [(false, "结构和数据"), (true, "仅结构")]
                        {
                            let target = copy_target.clone();
                            menu = menu.item(
                                tree_menu_item(
                                    &copy_view,
                                    label,
                                    assets::IconName::Copy,
                                    move |this, window, cx| {
                                        let name = format!("{}_copy", target.table.name);
                                        let change = if only_structure && mongo {
                                            TableChange::CopyCollectionStructure(name)
                                        } else if only_structure {
                                            TableChange::CopyStructure(name)
                                        } else {
                                            TableChange::Copy(name)
                                        };
                                        this.database_actions().prompt_table_change(
                                            target.clone(),
                                            change,
                                            window,
                                            cx,
                                        );
                                    },
                                )
                                .disabled(disabled),
                            );
                        }
                        menu
                    },
                );
                match kind {
                    DriverKind::Mysql => {
                        menu = menu.item(self.mysql_definition_item(&view, DefinitionKind::Table));
                    }
                    DriverKind::Sqlite => {
                        menu =
                            menu.item(self.sqlite_definition_item(&view, SqliteObjectKind::Table));
                    }
                    _ => {}
                }
            }
            if sql {
                menu = self.dump_menu(&view, menu, ready, false, window, cx);
            }
            let name = self.table.name.clone();
            let menu = menu.item(tree_menu_item(
                &view,
                "复制名称",
                assets::IconName::Copy,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(name.clone())),
            ));
            if sql || mongo {
                self.maintenance_menu(&view, kind, menu, ready, writable, window, cx)
            } else {
                menu
            }
        })
        .into_any_element()
    }
}

fn action_label(kind: DriverKind, change: &TableChange) -> &'static str {
    if kind == DriverKind::Mongodb {
        return match change {
            TableChange::Truncate => "清空集合",
            TableChange::Drop => "删除集合",
            TableChange::Copy(_) => "复制集合（结构和数据）",
            TableChange::CopyCollectionStructure(_) => "复制集合（仅结构）",
            TableChange::Rename(_) => "重命名集合",
            _ => "集合操作",
        };
    }
    match change {
        TableChange::Design(_) => "保存设计",
        TableChange::Create(_) => "新建表",
        TableChange::DeleteRows => "清空表",
        TableChange::Truncate
            if matches!(
                kind,
                DriverKind::Mysql | DriverKind::Postgres | DriverKind::Oracle | DriverKind::Dameng
            ) =>
        {
            "截断表"
        }
        TableChange::Truncate => "清空表",
        TableChange::CopyStructure(_) => "复制表（仅结构）",
        TableChange::Drop => "删除表",
        TableChange::Copy(_) => "复制表",
        TableChange::CopyCollectionStructure(_) => "复制集合（仅结构）",
        TableChange::Rename(_) => "重命名表",
    }
}

impl ConnectionBrowser {
    pub(super) fn remove_table_tab(&mut self, index: usize) {
        self.tables.remove(index);
        self.page = match self.page {
            DatabasePage::Table(active) if active == index => DatabasePage::Objects,
            DatabasePage::Table(active) if active > index => DatabasePage::Table(active - 1),
            other => other,
        };
    }
}

impl DatabaseState {
    fn focused_changeable_table(&self, window: &Window, cx: &App) -> Option<TableTarget> {
        if !self.objects_focus.is_focused(window) {
            return None;
        }
        let connection = &self.connections[self.index()?];
        if !connection.main.connected {
            return None;
        }
        let selected = connection.object_list_selection(cx)?;
        let Object::Table(table) = &Node::find(&connection.browse.nodes, selected)?.object else {
            return None;
        };
        if !connection.profile.config.kind().has_table_designer()
            && !connection.mongo_collection_can_change(table)
        {
            return None;
        }
        Some(TableTarget::new(connection, table))
    }
}

impl DatabaseActions<'_> {
    pub(super) fn rename_selected_table(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if let Some(target) = self.database.focused_changeable_table(window, cx) {
            self.start_table_rename(target, window, cx);
        }
    }

    pub(super) fn delete_selected_table(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if let Some(target) = self.database.focused_changeable_table(window, cx) {
            self.prompt_table_change(target, TableChange::Drop, window, cx);
        }
    }

    pub(super) fn start_table_rename(
        &mut self,
        target: TableTarget,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target.connection(self.database) else {
            return;
        };
        let object = Object::Table(target.table.clone());
        if (!connection.profile.config.kind().has_table_designer()
            && !connection.mongo_collection_can_change(&target.table))
            || !target.can_change(connection)
            || Node::find(&connection.browse.nodes, &object).is_none()
        {
            return;
        }
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.selected_group = None;
        self.database.connections[index].browse.list_selection = Some(object);
        let name =
            cx.new(|cx| InputState::new(window, cx).default_value(target.table.name.clone()));
        let table = target.table.clone();
        let subscription = cx.subscribe_in(&name, window, move |this, input, event, window, cx| {
            let Some(index) = this.database.connection_index(&target.connection) else {
                return;
            };
            let connection = &this.database.connections[index];
            if connection.generation != target.generation
                || !connection
                    .browse
                    .rename
                    .as_ref()
                    .is_some_and(|r| &r.name == input)
            {
                return;
            }
            match event {
                InputEvent::PressEnter { .. } => {
                    if connection.browse.changing_table.is_some() {
                        return;
                    }
                    let new_name = input.read(cx).value().to_string();
                    if new_name == target.table.name {
                        this.database.connections[index].browse.rename = None;
                        this.database.objects_focus.focus(window, cx);
                        cx.notify();
                        return;
                    }
                    let change = TableChange::Rename(new_name);
                    if let Err(error) =
                        change.validate(connection.profile.config.kind(), &target.table)
                    {
                        this.status.message = error.to_string();
                        this.status.error = true;
                        cx.notify();
                        return;
                    }
                    this.database_actions().run_table_change(
                        target.clone(),
                        change,
                        None,
                        false,
                        window,
                        cx,
                    );
                }
                InputEvent::Blur => {
                    this.database.connections[index].browse.rename = None;
                    cx.notify();
                }
                _ => {}
            }
        });
        name.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        self.database.connections[index].browse.rename = Some(TableRename {
            table,
            name,
            _subscription: subscription,
        });
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(super) fn table_name_editor(
        &self,
        connection: &DatabaseConnection,
        object: &Object,
        cx: &mut Context<Workbench>,
    ) -> Option<AnyElement> {
        let edit = connection.browse.rename.as_ref()?;
        if !matches!(object, Object::Table(table) if table == &edit.table) {
            return None;
        }
        let id = connection.profile.id.clone();
        Some(
            div()
                .id("database-table-rename-input")
                .test_support()
                .flex_1()
                .min_w_0()
                .on_action(cx.listener(move |this, _: &CloseOverlay, window, cx| {
                    if let Some(index) = this.database.connection_index(&id) {
                        this.database.connections[index].browse.rename = None;
                        this.database.objects_focus.focus(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&edit.name)
                        .small()
                        .focus_bordered(false)
                        .disabled(connection.browse.changing_table.as_ref() == Some(&edit.table)),
                )
                .into_any_element(),
        )
    }
}

impl DatabaseActions<'_> {
    pub(super) fn prompt_table_change(
        &mut self,
        target: TableTarget,
        change: TableChange,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target
            .connection(self.database)
            .filter(|c| target.can_change(c))
        else {
            return;
        };
        let kind = connection.profile.config.kind();
        let label = action_label(kind, &change);
        let mongo = kind == DriverKind::Mongodb;
        let name = match &change {
            TableChange::Copy(name)
            | TableChange::CopyStructure(name)
            | TableChange::CopyCollectionStructure(name) => name,
            TableChange::DeleteRows | TableChange::Truncate | TableChange::Drop => {
                if self.database.table_change_prompt {
                    return;
                }
                let detail = match &change {
                    TableChange::Truncate if mongo => {
                        "将永久删除集合中的全部文档，保留集合及其索引。"
                    }
                    TableChange::Drop if mongo => "将永久删除此集合及其全部文档和索引。",
                    TableChange::DeleteRows => {
                        "将通过 DELETE 删除全部记录，触发删除触发器，保留自增计数。"
                    }
                    TableChange::Truncate if kind == DriverKind::Mysql => {
                        "将通过 TRUNCATE 删除全部记录并重置自增计数。"
                    }
                    TableChange::Truncate => "将永久删除这张表的全部记录，保留表结构。",
                    TableChange::Drop => "将永久删除这张表及其全部记录。",
                    _ => unreachable!(),
                };
                let answer = dialogs::confirm(label, detail, Some("取消"), label, window, cx);
                self.database.table_change_prompt = true;
                cx.spawn_in(window, async move |view, cx| {
                    let confirmed = answer.await.unwrap_or(false);
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.database.table_change_prompt = false;
                        if confirmed {
                            this.database_actions()
                                .run_table_change(target, change, None, false, window, cx)
                        }
                    });
                })
                .detach();
                return;
            }
            _ => return,
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name.clone())
                .placeholder(tr("名称"))
        });
        let view = cx.entity().downgrade();
        let structure_only = matches!(
            change,
            TableChange::CopyStructure(_) | TableChange::CopyCollectionStructure(_)
        );
        let focus = std::cell::Cell::new(true);
        let validation = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            if focus.replace(false) {
                input.read(cx).focus_handle(cx).focus(window, cx);
                input.update(cx, |state, cx| state.select_all(window, cx));
            }
            let field = input.clone();
            let target = target.clone();
            let view = view.clone();
            let message = validation.clone();
            dialog
                .title(label)
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text(label)
                .child(
                    div()
                        .id("table-action-name")
                        .test_support()
                        .child(Input::new(&input)),
                )
                .child(if structure_only && !mongo {
                    "复制字段和索引，目标表为空。外键、触发器及权限需单独配置。"
                } else if structure_only {
                    "复制集合的选项和索引，目标集合为空。"
                } else if mongo {
                    "复制集合的选项、索引和文档。"
                } else {
                    "复制字段、索引和数据。外键、触发器及权限需单独配置。"
                })
                .when(!validation.borrow().is_empty(), |dialog| {
                    dialog.child(validation.borrow().clone())
                })
                .on_ok(move |_, window, cx| {
                    let name = field.read(cx).value().to_string();
                    let change = if structure_only && !mongo {
                        TableChange::CopyStructure(name)
                    } else if structure_only {
                        TableChange::CopyCollectionStructure(name)
                    } else {
                        TableChange::Copy(name)
                    };
                    if let Err(error) = change.validate(kind, &target.table) {
                        *message.borrow_mut() = error.to_string();
                        window.refresh();
                        return false;
                    }
                    let _ = view.update(cx, |this, cx| {
                        this.database_actions().run_table_change(
                            target.clone(),
                            change,
                            None,
                            false,
                            window,
                            cx,
                        )
                    });
                    true
                })
        });
    }

    pub(super) fn run_table_change(
        &mut self,
        target: TableTarget,
        change: TableChange,
        design: Option<usize>,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let result =
            (|| -> anyhow::Result<_> {
                let c = target
                    .connection(self.database)
                    .context("连接已关闭或已重新打开，请重新选择表")?;
                anyhow::ensure!(
                    c.profile.config.kind() != DriverKind::Mongodb
                        || c.mongo_collection_can_change(&target.table),
                    "请重新选择可编辑的集合"
                );
                anyhow::ensure!(
                    target.available(
                        c,
                        matches!(&change, TableChange::Design(edit) if edit.before.is_some())
                    ),
                    "请等待操作完成，并先提交或撤销该表的暂存改动"
                );
                c.browse.session.as_ref().context("浏览会话已关闭")?.load(
                    BrowseRequest::ChangeTable {
                        table: target.table.clone(),
                        change: change.clone(),
                    },
                )
            })();
        let response = match result {
            Ok(response) => response,
            Err(error) => {
                self.status.message = error.to_string();
                if let Some(draft) =
                    self.database
                        .connection_index(&target.connection)
                        .and_then(|i| {
                            self.database.connections[i]
                                .browse
                                .designs
                                .get_mut(&design?)
                        })
                {
                    draft.error = Some(self.status.message.clone());
                }
                self.status.error = true;
                cx.notify();
                return;
            }
        };
        let index = self.database.connection_index(&target.connection).unwrap();
        let kind = self.database.connections[index].profile.config.kind();
        let label = action_label(kind, &change);
        let browse = &mut self.database.connections[index].browse;
        browse.changing_table = Some(target.table.clone());
        if let Some(draft) = design.and_then(|id| browse.designs.get_mut(&id)) {
            draft.saving = true;
            draft.error = None;
        } else if let Some(tab) = browse.tables.iter_mut().find(|t| t.object == target.table) {
            tab.busy = true;
        }
        self.status.message = format!("正在{label} · {}", target.table.label());
        self.status.error = false;
        cx.spawn_in(window, async move |view, cx| {
            let result = response
                .await
                .context("表操作结果未知，请刷新核对")
                .and_then(|r| r)
                .and_then(|reply| {
                    anyhow::ensure!(
                        matches!(reply, BrowseReply::TableChanged),
                        "表操作返回了不匹配的结果"
                    );
                    Ok(())
                });
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this
                    .database
                    .connection_index(&target.connection)
                    .filter(|&i| this.database.connections[i].generation == target.generation)
                else {
                    return;
                };
                let browse = &mut this.database.connections[index].browse;
                browse.changing_table = None;
                let active_connection =
                    this.database.active.as_deref() == Some(target.connection.as_str());
                let tab = browse
                    .tables
                    .iter()
                    .position(|t| t.object == target.table)
                    .filter(|_| design.is_none());
                if let Some(i) = tab {
                    browse.tables[i].busy = false;
                }
                if let Err(error) = result {
                    this.status.message =
                        format!("{} · {} · {error:#}", label, target.table.label());
                    this.status.error = true;
                    let partial =
                        error.downcast_ref::<devkit::database::catalog::design::PartialDesign>();
                    if let Some(draft) = design.and_then(|id| browse.designs.get_mut(&id)) {
                        if let Some(partial) = partial {
                            draft.sheet.recover(partial);
                        }
                        draft.saving = false;
                        draft.error = Some(this.status.message.clone());
                    }
                    if let Some(i) = tab {
                        if let Some(partial) = partial {
                            let tab = &mut browse.tables[i];
                            if let Some(sheet) = &mut tab.designer {
                                sheet.recover(partial);
                            }
                            tab.data = None;
                            tab.structure = None;
                            tab.draft = None;
                        }
                        browse.tables[i].error = Some(this.status.message.clone());
                    }
                    if partial.is_some() {
                        let folder = match &target.table.schema {
                            Some(schema) => Object::Schema {
                                database: target.table.database.clone(),
                                name: schema.clone(),
                            },
                            None => Object::Folder {
                                database: target.table.database.clone(),
                                section: Section::Tables,
                            },
                        };
                        this.database_actions().load_database_catalog(
                            target.connection.clone(),
                            Some(folder),
                            window,
                            cx,
                        );
                    }
                    cx.notify();
                    return;
                }
                let parent = match &target.table.schema {
                    Some(schema) => Object::Schema {
                        database: target.table.database.clone(),
                        name: schema.clone(),
                    },
                    None if kind == DriverKind::Mongodb => {
                        Object::Database(target.table.database.clone())
                    }
                    None => Object::Folder {
                        database: target.table.database.clone(),
                        section: Section::Tables,
                    },
                };
                if let Some(key) = design {
                    let tab_order = browse.designs.get(&key).map(|draft| draft.tab_order);
                    let previous = browse.page;
                    browse.remove_design(key);
                    if !close_after_save && previous == DatabasePage::NewTable(key) {
                        browse.selected = Some(match &target.table.schema {
                            Some(schema) => Object::pg_tables(&target.table.database, schema),
                            None => Object::Folder {
                                database: target.table.database.clone(),
                                section: if kind == DriverKind::Mongodb {
                                    Section::Collections
                                } else {
                                    Section::Tables
                                },
                            },
                        });
                        browse.list_selection = Some(Object::Table(target.table.clone()));
                        if parent.can_expand_in_tree()
                            && let Some(node) = Node::find_mut(&mut browse.nodes, &parent)
                        {
                            node.expanded = true;
                        }
                    }
                    this.database_actions().load_database_catalog(
                        target.connection.clone(),
                        Some(parent),
                        window,
                        cx,
                    );
                    if !close_after_save {
                        this.database_actions().open_database_table_at(
                            target.connection,
                            target.table,
                            TableMode::Structure,
                            tab_order,
                            window,
                            cx,
                        );
                        if previous != DatabasePage::NewTable(key) {
                            this.database.connections[index].browse.page = previous;
                        }
                    } else if active_connection && previous == DatabasePage::NewTable(key) {
                        this.database.focus(window, cx);
                    }
                    this.status.message = "已创建表".into();
                    this.status.error = false;
                    cx.notify();
                    return;
                }
                let closed_active_tab = close_after_save
                    && active_connection
                    && tab.is_some_and(|i| browse.page == DatabasePage::Table(i));
                let mut reload = None;
                if let Some(i) = tab {
                    if change == TableChange::Drop || close_after_save {
                        browse.remove_table_tab(i);
                    } else if !matches!(
                        change,
                        TableChange::Copy(_)
                            | TableChange::CopyStructure(_)
                            | TableChange::CopyCollectionStructure(_)
                    ) {
                        let tab = &mut browse.tables[i];
                        if let TableChange::Rename(name) = &change {
                            tab.object.name = name.clone();
                        }
                        tab.structure = None;
                        if let Some(sheet) = &tab.designer {
                            tab.structure_index = sheet.part;
                        }
                        tab.designer = None;
                        tab.data = None;
                        tab.draft = None;
                        tab.error = None;
                        tab.notice = None;
                        tab.refresh_grid(cx);
                        reload = Some((tab.object.clone(), tab.mode));
                    }
                }
                let old = Object::Table(target.table.clone());
                let restore_list_focus = matches!(change, TableChange::Rename(_))
                    && browse.rename.take().is_some_and(|editor| {
                        editor.name.read(cx).focus_handle(cx).is_focused(window)
                    });
                if browse.list_selection.as_ref() == Some(&old) {
                    match &change {
                        TableChange::Drop => browse.list_selection = None,
                        TableChange::Rename(name) => {
                            browse.list_selection = Some(Object::Table(TableRef {
                                name: name.clone(),
                                ..target.table.clone()
                            }));
                        }
                        _ => {}
                    }
                }
                if change == TableChange::Drop
                    && browse.selected.is_none()
                    && Node::find(&browse.nodes, &parent).is_some()
                {
                    browse.selected = Some(parent.clone());
                }
                this.status.message = format!("{label}完成 · {}", target.table.label());
                if restore_list_focus {
                    this.database.objects_focus.focus(window, cx);
                }
                this.status.error = false;
                this.database_actions().load_database_catalog(
                    target.connection.clone(),
                    Some(parent),
                    window,
                    cx,
                );
                if let Some((table, mode)) = reload {
                    this.database_actions().load_database_table(
                        target.connection,
                        table,
                        mode,
                        0,
                        window,
                        cx,
                    );
                }
                if closed_active_tab {
                    this.database.focus(window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
