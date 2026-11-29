#[cfg(test)]
mod tests;

use super::*;
use devkit::database::catalog::TableChange;
use gpui_kit::component::WindowExt;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableSurface {
    Tree,
    List,
}

impl TableSurface {
    pub(super) fn focus(self, database: &DatabaseState) -> &FocusHandle {
        match self {
            Self::Tree => &database.tree_focus,
            Self::List => &database.objects_focus,
        }
    }
}

pub(super) struct TableRename {
    table: TableRef,
    surface: TableSurface,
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
    pub(super) fn connection<'a>(&self, view: &'a Workbench) -> Option<&'a DatabaseConnection> {
        let connection =
            &view.database.connections[view.database.connection_index(&self.connection)?];
        (connection.main.connected && connection.generation == self.generation)
            .then_some(connection)
    }
    pub(super) fn can_change(&self, connection: &DatabaseConnection) -> bool {
        self.available(connection, false)
    }
    fn available(&self, connection: &DatabaseConnection, saving_design: bool) -> bool {
        !matches!(&connection.profile.config, ConnectionConfig::Sqlite(s) if s.read_only)
            && self.read_available(connection, saving_design)
    }
    pub(super) fn read_available(
        &self,
        connection: &DatabaseConnection,
        saving_design: bool,
    ) -> bool {
        connection.browse.changing_table.is_none()
            && !connection.browse.loading
            && !connection.browse.nodes.iter().any(Node::loading)
            && !connection.browse.tables.iter().any(|t| {
                t.object == self.table
                    && (t.busy
                        || t.data_pending()
                        || t.transaction.is_some()
                        || (!saving_design
                            && t.designer.as_ref().is_some_and(TableDesigner::dirty)))
            })
    }
    pub(super) fn with_menu(
        self,
        row: impl ContextMenuExt + IntoElement + 'static,
        surface: TableSurface,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let target = self.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if target.connection(this).is_none() {
                    return;
                }
                let object = Object::Table(target.table.clone());
                surface.focus(&this.database).focus(window, cx);
                if surface == TableSurface::Tree {
                    this.toggle_database_object(
                        target.connection.clone(),
                        object,
                        false,
                        window,
                        cx,
                    );
                } else if let Some(index) = this.database.connection_index(&target.connection) {
                    this.database.connections[index].browse.list_selection = Some(object);
                    cx.notify();
                }
            }),
        )
        .context_menu(move |menu, window, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = self.connection(entity.read(cx)) else {
                return menu;
            };
            let kind = connection.profile.config.kind();
            let sql = kind.language() == "sql";
            let ready = connection.catalog_scope_ready(Some(&self.table.database))
                && connection.can_manage(cx);
            let writable = self.can_change(connection);
            let mongo = kind == DriverKind::Mongodb;
            let mongo_view = mongo && connection.mongo_is_view(&self.table);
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
                    if kind.has_table_designer() {
                        "设计表"
                    } else {
                        "查看结构"
                    },
                    assets::IconName::TableProperties,
                    TableMode::Structure,
                ),
            ] {
                let target = self.clone();
                menu = menu.item(tree_menu_item(
                    &view,
                    label,
                    icon,
                    move |this, window, cx| {
                        if target.connection(this).is_some() {
                            this.database.active = Some(target.connection.clone());
                            this.open_database_table_mode(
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
            if sql || (mongo && !mongo_view) {
                let disabled = !self.can_change(connection)
                    || (mongo && !connection.mongo_collection_can_change(&self.table));
                let target = self.clone();
                menu = menu.separator().item(
                    tree_menu_item(
                        &view,
                        if mongo {
                            "重命名集合"
                        } else {
                            "重命名表"
                        },
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.start_table_rename(target.clone(), surface, window, cx)
                        },
                    )
                    .action(Box::new(RenameDatabaseTable))
                    .disabled(disabled),
                );
                let mut changes = vec![
                    (
                        TableChange::Copy(format!("{}_copy", self.table.name)),
                        assets::IconName::Copy,
                    ),
                    (TableChange::Truncate, assets::IconName::Eraser),
                    (TableChange::Drop, assets::IconName::Trash),
                ];
                if matches!(kind, DriverKind::Mysql | DriverKind::Postgres) {
                    changes[0] = (TableChange::DeleteRows, assets::IconName::Eraser);
                }
                if kind == DriverKind::Sqlite {
                    changes = vec![
                        (TableChange::DeleteRows, assets::IconName::Eraser),
                        (TableChange::Drop, assets::IconName::Trash),
                    ];
                }
                if mongo {
                    changes.retain(|(change, _)| !matches!(change, TableChange::Copy(_)));
                }
                for (change, icon) in changes {
                    let target = self.clone();
                    let delete = change == TableChange::Drop;
                    menu = menu.item(
                        tree_menu_item(
                            &view,
                            action_label(kind, &change),
                            icon,
                            move |this, window, cx| {
                                this.prompt_table_change(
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
                menu = self.mongo_collection_menu(&view, connection, menu);
            }
            if kind == DriverKind::Sqlite {
                menu = menu
                    .separator()
                    .item(self.sqlite_definition_item(&view, SqliteObjectKind::Table));
                menu = self.transfer_menu(&view, connection, menu);
                menu = connection.sqlite_section_actions(&view, menu, &Section::Tables);
            }
            if kind.has_table_designer() {
                let folder = match &self.table.schema {
                    Some(schema) => Object::pg_tables(&self.table.database, schema),
                    None => Object::Folder {
                        database: self.table.database.clone(),
                        section: Section::Tables,
                    },
                };
                let target = self.clone();
                let refresh_folder = folder.clone();
                menu = self
                    .transfer_menu(&view, connection, menu)
                    .separator()
                    .item(DatabaseConnection::new_table_item(
                        &view,
                        self.connection.clone(),
                        self.generation,
                        folder,
                    ))
                    .item(
                        tree_menu_item(
                            &view,
                            "刷新",
                            assets::IconName::RefreshCw,
                            move |this, window, cx| {
                                if target.connection(this).is_some() {
                                    this.load_database_catalog(
                                        target.connection.clone(),
                                        Some(refresh_folder.clone()),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        )
                        .disabled(connection.browse.working()),
                    );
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
                                        this.prompt_table_change(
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
                if kind == DriverKind::Mysql {
                    menu = menu.item(self.mysql_definition_item(&view, DefinitionKind::Table));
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
        TableChange::Truncate if matches!(kind, DriverKind::Mysql | DriverKind::Postgres) => {
            "截断表"
        }
        TableChange::Truncate => "清空表",
        TableChange::CopyStructure(_) => "复制表（仅结构）",
        TableChange::Drop => "删除表",
        TableChange::Copy(_) => "复制表",
        TableChange::CopyCollectionStructure(_) => "复制集合（仅结构）",
        TableChange::Rename(_) => "重命名表",
        TableChange::AddColumn { .. } => "添加字段",
        TableChange::RenameColumn { .. } => "重命名字段",
        TableChange::DropColumn(_) => "删除字段",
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

impl Workbench {
    fn focused_changeable_table(
        &self,
        surface: TableSurface,
        window: &Window,
    ) -> Option<TableTarget> {
        if !surface.focus(&self.database).is_focused(window)
            || (surface == TableSurface::Tree && self.database.selected_group.is_some())
        {
            return None;
        }
        let connection = &self.database.connections[self.database.index()?];
        if !connection.main.connected {
            return None;
        }
        let selected = match surface {
            TableSurface::Tree => &connection.browse.selected,
            TableSurface::List => &connection.browse.list_selection,
        }
        .as_ref()?;
        let Object::Table(table) = &Node::find(&connection.browse.nodes, selected)?.object else {
            return None;
        };
        if connection.profile.config.kind().language() != "sql"
            && !connection.mongo_collection_can_change(table)
        {
            return None;
        }
        Some(TableTarget::new(connection, table))
    }

    pub(super) fn rename_selected_table(
        &mut self,
        surface: TableSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.focused_changeable_table(surface, window) {
            self.start_table_rename(target, surface, window, cx);
        }
    }

    pub(super) fn delete_selected_table(
        &mut self,
        surface: TableSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.focused_changeable_table(surface, window) {
            self.prompt_table_change(target, TableChange::Drop, window, cx);
        }
    }

    fn start_table_rename(
        &mut self,
        target: TableTarget,
        surface: TableSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let object = Object::Table(target.table.clone());
        if (connection.profile.config.kind().language() != "sql"
            && !connection.mongo_collection_can_change(&target.table))
            || !target.can_change(connection)
            || Node::find(&connection.browse.nodes, &object).is_none()
        {
            return;
        }
        let index = self.database.connection_index(&target.connection).unwrap();
        if surface == TableSurface::Tree {
            self.toggle_database_object(target.connection.clone(), object, false, window, cx);
        } else {
            self.database.selected_group = None;
            self.database.connections[index].browse.list_selection = Some(object);
        }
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
                        surface.focus(&this.database).focus(window, cx);
                        cx.notify();
                        return;
                    }
                    let change = TableChange::Rename(new_name);
                    if let Err(error) =
                        change.validate(connection.profile.config.kind(), &target.table)
                    {
                        this.status = error.to_string();
                        this.status_error = true;
                        cx.notify();
                        return;
                    }
                    this.run_table_change(target.clone(), change, None, window, cx);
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
            surface,
            name,
            _subscription: subscription,
        });
        cx.notify();
    }

    pub(super) fn table_name_editor(
        &self,
        connection: &DatabaseConnection,
        object: &Object,
        surface: TableSurface,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let edit = connection.browse.rename.as_ref()?;
        if edit.surface != surface
            || !matches!(object, Object::Table(table) if table == &edit.table)
        {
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
                        surface.focus(&this.database).focus(window, cx);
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

    fn prompt_table_change(
        &mut self,
        target: TableTarget,
        change: TableChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self).filter(|c| target.can_change(c)) else {
            return;
        };
        let kind = connection.profile.config.kind();
        let label = action_label(kind, &change);
        let mongo = kind == DriverKind::Mongodb;
        let destination = format!("{} · {}", connection.profile.name, target.table.label());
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
                        format!("{destination}\n将永久删除集合中的全部文档，保留集合及其索引。")
                    }
                    TableChange::Drop if mongo => {
                        format!("{destination}\n将永久删除此集合及其全部文档和索引。")
                    }
                    TableChange::DeleteRows => format!(
                        "{destination}\n将通过 DELETE 删除全部记录，触发删除触发器，保留自增计数。"
                    ),
                    TableChange::Truncate if kind == DriverKind::Mysql => {
                        format!("{destination}\n将通过 TRUNCATE 删除全部记录并重置自增计数。")
                    }
                    TableChange::Truncate => {
                        format!("{destination}\n将永久删除这张表的全部记录，保留表结构。")
                    }
                    TableChange::Drop => format!("{destination}\n将永久删除这张表及其全部记录。"),
                    _ => unreachable!(),
                };
                let answer = dialogs::confirm(label, detail, Some("取消"), label, window, cx);
                self.database.table_change_prompt = true;
                cx.spawn_in(window, async move |view, cx| {
                    let confirmed = answer.await.unwrap_or(false);
                    let _ = view.update_in(cx, |this, window, cx| {
                        this.database.table_change_prompt = false;
                        if confirmed {
                            this.run_table_change(target, change, None, window, cx)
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
                .placeholder("名称")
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
                .description(destination.clone())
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
                        this.run_table_change(target.clone(), change, None, window, cx)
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result =
            (|| -> anyhow::Result<_> {
                let c = target
                    .connection(self)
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
                self.status = error.to_string();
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
                    draft.error = Some(self.status.clone());
                }
                self.status_error = true;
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
        self.status = format!("正在{label} · {}", target.table.label());
        self.status_error = false;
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
                let tab = browse
                    .tables
                    .iter()
                    .position(|t| t.object == target.table)
                    .filter(|_| design.is_none());
                if let Some(i) = tab {
                    browse.tables[i].busy = false;
                }
                if let Err(error) = result {
                    this.status = format!("{} · {} · {error:#}", label, target.table.label());
                    this.status_error = true;
                    let partial =
                        error.downcast_ref::<devkit::database::catalog::design::PartialDesign>();
                    if let Some(draft) = design.and_then(|id| browse.designs.get_mut(&id)) {
                        if let Some(partial) = partial {
                            draft.sheet.recover(partial);
                        }
                        draft.saving = false;
                        draft.error = Some(this.status.clone());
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
                        browse.tables[i].error = Some(this.status.clone());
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
                        this.load_database_catalog(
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
                    browse.designs.remove(&key);
                    let previous = browse.page;
                    if previous == DatabasePage::NewTable(key) {
                        browse.selected = Some(Object::Table(target.table.clone()));
                        browse.list_selection = browse.selected.clone();
                        for object in [
                            Object::Folder {
                                database: target.table.database.clone(),
                                section: Section::Tables,
                            },
                            parent.clone(),
                        ] {
                            if let Some(node) = Node::find_mut(&mut browse.nodes, &object) {
                                node.expanded = true;
                            }
                        }
                    }
                    this.load_database_catalog(target.connection.clone(), Some(parent), window, cx);
                    this.open_database_table_mode(
                        target.connection,
                        target.table,
                        TableMode::Structure,
                        window,
                        cx,
                    );
                    if previous != DatabasePage::NewTable(key) {
                        this.database.connections[index].browse.page = previous;
                    }
                    this.status = "已创建表".into();
                    this.status_error = false;
                    cx.notify();
                    return;
                }
                let mut reload = None;
                if let Some(i) = tab {
                    if change == TableChange::Drop {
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
                let rename_focus = if matches!(change, TableChange::Rename(_)) {
                    browse
                        .rename
                        .take()
                        .filter(|editor| editor.name.read(cx).focus_handle(cx).is_focused(window))
                        .map(|e| e.surface)
                } else {
                    None
                };
                for selection in [&mut browse.selected, &mut browse.list_selection] {
                    if selection.as_ref() == Some(&old) {
                        match &change {
                            TableChange::Drop => *selection = None,
                            TableChange::Rename(name) => {
                                *selection = Some(Object::Table(TableRef {
                                    name: name.clone(),
                                    ..target.table.clone()
                                }))
                            }
                            _ => {}
                        }
                    }
                }
                if change == TableChange::Drop
                    && browse.selected.is_none()
                    && Node::find(&browse.nodes, &parent).is_some()
                {
                    browse.selected = Some(parent.clone());
                }
                this.status = format!("{label}完成 · {}", target.table.label());
                if let Some(surface) = rename_focus {
                    surface.focus(&this.database).focus(window, cx);
                }
                this.status_error = false;
                this.load_database_catalog(target.connection.clone(), Some(parent), window, cx);
                if let Some((table, mode)) = reload {
                    this.load_database_table(target.connection, table, mode, 0, window, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
