use super::*;
use devkit::database::catalog::TableChange;
use gpui_kit::component::WindowExt;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TableSurface {
    Tree,
    List,
}

impl TableSurface {
    fn focus(self, database: &DatabaseState) -> &FocusHandle {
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
    connection: String,
    generation: u64,
    table: TableRef,
}

impl TableTarget {
    pub(super) fn new(connection: &DatabaseConnection, table: &TableRef) -> Self {
        Self {
            connection: connection.profile.id.clone(),
            generation: connection.generation,
            table: table.clone(),
        }
    }
    fn connection<'a>(&self, view: &'a Workbench) -> Option<&'a DatabaseConnection> {
        let connection =
            &view.database.connections[view.database.connection_index(&self.connection)?];
        (connection.main.connected && connection.generation == self.generation)
            .then_some(connection)
    }
    fn can_change(&self, connection: &DatabaseConnection) -> bool {
        self.available(connection, false)
    }
    fn available(&self, connection: &DatabaseConnection, saving_design: bool) -> bool {
        connection.browse.changing_table.is_none()
            && !connection.browse.loading
            && !connection.browse.nodes.iter().any(Node::loading)
            && !connection.browse.tables.iter().any(|t| {
                t.object == self.table
                    && (t.busy
                        || t.data_pending()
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
        .context_menu(move |menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = self.connection(entity.read(cx)) else {
                return menu;
            };
            let kind = connection.profile.config.kind();
            let sql = kind.language() == "sql";
            let open = match kind {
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
            if sql {
                let disabled = !self.can_change(connection);
                let target = self.clone();
                menu = menu.separator().item(
                    tree_menu_item(
                        &view,
                        "重命名表",
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.start_table_rename(target.clone(), surface, window, cx)
                        },
                    )
                    .action(Box::new(RenameDatabaseTable))
                    .disabled(disabled),
                );
                for (change, icon) in [
                    (
                        TableChange::Copy(format!("{}_copy", self.table.name)),
                        assets::IconName::Copy,
                    ),
                    (TableChange::Truncate, assets::IconName::Eraser),
                    (TableChange::Drop, assets::IconName::Trash),
                ] {
                    let target = self.clone();
                    let delete = change == TableChange::Drop;
                    menu = menu.item(
                        tree_menu_item(
                            &view,
                            action_label(&change),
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
            menu
        })
        .into_any_element()
    }
}

fn action_label(change: &TableChange) -> &'static str {
    match change {
        TableChange::Design(_) => "保存设计",
        TableChange::Create(_) => "新建表",
        TableChange::Truncate => "清空表",
        TableChange::Drop => "删除表",
        TableChange::Copy(_) => "复制表",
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
    fn focused_sql_table(&self, surface: TableSurface, window: &Window) -> Option<TableTarget> {
        if !surface.focus(&self.database).is_focused(window)
            || (surface == TableSurface::Tree && self.database.selected_group.is_some())
        {
            return None;
        }
        let connection = &self.database.connections[self.database.index()?];
        if !connection.main.connected || connection.profile.config.kind().language() != "sql" {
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
        Some(TableTarget::new(connection, table))
    }

    pub(super) fn rename_selected_table(
        &mut self,
        surface: TableSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.focused_sql_table(surface, window) {
            self.start_table_rename(target, surface, window, cx);
        }
    }

    pub(super) fn delete_selected_table(
        &mut self,
        surface: TableSurface,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.focused_sql_table(surface, window) {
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
        if connection.profile.config.kind().language() != "sql"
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
        let label = action_label(&change);
        let destination = format!("{} · {}", connection.profile.name, target.table.label());
        let name = match &change {
            TableChange::Copy(name) => name,
            TableChange::Truncate | TableChange::Drop => {
                if self.database.table_change_prompt {
                    return;
                }
                let detail = match &change {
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
                .child("复制字段、索引和数据。外键、触发器及权限需单独配置。")
                .when(!validation.borrow().is_empty(), |dialog| {
                    dialog.child(validation.borrow().clone())
                })
                .on_ok(move |_, window, cx| {
                    let name = field.read(cx).value().to_string();
                    let change = TableChange::Copy(name);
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
        let browse = &mut self.database.connections[index].browse;
        browse.changing_table = Some(target.table.clone());
        if let Some(draft) = design.and_then(|id| browse.designs.get_mut(&id)) {
            draft.saving = true;
            draft.error = None;
        } else if let Some(tab) = browse.tables.iter_mut().find(|t| t.object == target.table) {
            tab.busy = true;
        }
        self.status = format!("正在{} · {}", action_label(&change), target.table.label());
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
                    this.status = format!(
                        "{} · {} · {error:#}",
                        action_label(&change),
                        target.table.label()
                    );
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
                    } else if !matches!(change, TableChange::Copy(_)) {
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
                this.status = format!("{}完成 · {}", action_label(&change), target.table.label());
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
