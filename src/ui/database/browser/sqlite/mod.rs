#[cfg(test)]
mod tests;

use super::*;
use gpui_kit::component::WindowExt;

impl Section {
    pub(super) fn sqlite_kind(&self) -> Option<SqliteObjectKind> {
        Some(match self {
            Self::Tables => SqliteObjectKind::Table,
            Self::Views => SqliteObjectKind::View,
            Self::Indexes => SqliteObjectKind::Index,
            Self::Triggers => SqliteObjectKind::Trigger,
            _ => return None,
        })
    }
    pub(super) fn from_sqlite(kind: SqliteObjectKind) -> Self {
        match kind {
            SqliteObjectKind::Table => Self::Tables,
            SqliteObjectKind::View => Self::Views,
            SqliteObjectKind::Index => Self::Indexes,
            SqliteObjectKind::Trigger => Self::Triggers,
        }
    }
}

fn object(name: &str) -> TableRef {
    TableRef {
        database: "main".into(),
        schema: None,
        name: name.into(),
    }
}

impl TableTarget {
    pub(super) fn sqlite_definition_item(
        &self,
        view: &WeakEntity<Workbench>,
        kind: SqliteObjectKind,
    ) -> PopupMenuItem {
        let target = self.clone();
        tree_menu_item(
            view,
            if kind == SqliteObjectKind::Table {
                "查看建表 SQL"
            } else {
                "查看定义"
            },
            assets::IconName::FileCode,
            move |this, window, cx| {
                if target.connection(&this.database).is_some() {
                    this.database_actions().show_object_definition(
                        &target.connection,
                        &target.table.label(),
                        BrowseRequest::SqliteDefinition {
                            kind,
                            name: target.table.name.clone(),
                        },
                        window,
                        cx,
                    );
                }
            },
        )
    }
}

impl DatabaseConnection {
    pub(super) fn sqlite_database_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        database: Option<&str>,
    ) -> PopupMenu {
        let menu = if let Some(database) = database {
            menu.item(self.new_query_item(view, database))
        } else {
            menu
        };
        menu.item(self.sql_script_item(view, database))
            .item(self.catalog_refresh_item(view, database))
    }

    pub(super) fn sqlite_section_actions(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        section: &Section,
    ) -> PopupMenu {
        if *section == Section::Queries {
            return self.sqlite_database_menu(view, menu, Some("main"));
        }
        let id = self.profile.id.clone();
        let folder = Object::Folder {
            database: "main".into(),
            section: section.clone(),
        };
        let target = TableTarget::new(self, &object(""));
        let item = |label, kind| {
            let target = target.clone();
            tree_menu_item(
                view,
                label,
                assets::IconName::FilePlus,
                move |this, w, cx| {
                    this.database_actions().open_sqlite_object_designer(
                        target.clone(),
                        kind,
                        false,
                        w,
                        cx,
                    );
                },
            )
        };
        let create = match section {
            Section::Tables => {
                Self::new_table_item(view, id.clone(), self.generation, folder.clone())
            }
            Section::Indexes => item("新建索引…", SqliteObjectKind::Index),
            Section::Triggers => item("新建触发器…", SqliteObjectKind::Trigger),
            _ => return menu,
        };
        menu.item(create)
            .item(self.catalog_list_refresh_item(view, Some(folder)))
    }
}

impl TablePage {
    pub(super) fn apply_sqlite_design_object(&mut self) {
        if let Some(designer) = &mut self.designer
            && let Some((group, name)) = self.sqlite_design_object.take()
            && self.sqlite_design_writable
        {
            designer.select_sqlite_object(group, name.as_deref());
            self.structure_index = designer.part;
        }
    }
}

impl DatabaseActions<'_> {
    fn open_sqlite_object_designer(
        &mut self,
        target: TableTarget,
        kind: SqliteObjectKind,
        existing: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let (group, title) = match kind {
            SqliteObjectKind::Index => (ItemGroup::Index, "新建索引"),
            SqliteObjectKind::Trigger => (ItemGroup::Trigger, "新建触发器"),
            _ => return,
        };
        let Some(session) = target
            .connection(self.database)
            .and_then(|c| c.browse.session.as_ref())
        else {
            return;
        };
        let name = existing.then(|| target.table.name.clone());
        let response = session.load(BrowseRequest::SqliteDesignTables {
            object: name.clone().map(|name| (kind, name)),
        });
        cx.spawn_in(window, async move |view, cx| {
            let result = async {
                let reply = response?
                    .await
                    .context("读取 SQLite 表时浏览会话已关闭")??;
                let BrowseReply::Names(names) = reply else {
                    anyhow::bail!("SQLite 返回了意外的目录类型");
                };
                anyhow::ensure!(
                    !names.is_empty(),
                    "{}",
                    if existing {
                        "只能设计普通表的索引和触发器"
                    } else {
                        "请先创建普通表"
                    }
                );
                Ok::<_, anyhow::Error>(names)
            }
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                if target.connection(&this.database).is_none()
                    || this.database.index() != this.database.connection_index(&target.connection)
                {
                    return;
                }
                match result {
                    Ok(tables) if existing => {
                        this.database_actions().open_sqlite_design_part(
                            &target,
                            &tables[0],
                            (group, name),
                            window,
                            cx,
                        );
                    }
                    Ok(tables) => {
                        let tables: Vec<SharedString> =
                            tables.into_iter().map(Into::into).collect();
                        let picker = cx
                            .new(|cx| SelectState::new(tables, None, window, cx).searchable(true));
                        let owner = cx.entity().downgrade();
                        dialogs::open(
                            window,
                            cx,
                            dialogs::COMPACT,
                            tr(title),
                            move |dialog, _, cx| {
                                let state = picker.clone();
                                let owner = owner.clone();
                                let target = target.clone();
                                dialog
                                    .on_ok(|_, _, _| false)
                                    .child(
                                        dialogs::body()
                                            .id("sqlite-design-table-picker")
                                            .test_support()
                                            .child(
                                                Select::new(&picker).placeholder(tr("选择所属表")),
                                            ),
                                    )
                                    .footer(
                                        dialogs::footer(cx)
                                            .child(
                                                dialogs::button("sqlite-design-table-cancel")
                                                    .ghost()
                                                    .label(tr("取消"))
                                                    .on_click(|_, window, cx| {
                                                        window.close_dialog(cx)
                                                    }),
                                            )
                                            .child(
                                                dialogs::button("sqlite-design-table-confirm")
                                                    .label(tr("打开表设计"))
                                                    .primary()
                                                    .on_click(move |_, window, cx| {
                                                        let Some(name) = state
                                                            .read(cx)
                                                            .selected_value()
                                                            .map(ToString::to_string)
                                                        else {
                                                            return;
                                                        };
                                                        window.close_dialog(cx);
                                                        let _ = owner.update(cx, |this, cx| {
                                                            this.database_actions()
                                                                .open_sqlite_design_part(
                                                                    &target,
                                                                    &name,
                                                                    (group, None),
                                                                    window,
                                                                    cx,
                                                                );
                                                        });
                                                    }),
                                            ),
                                    )
                            },
                        );
                    }
                    Err(error) => {
                        this.status.message = format!("无法打开 SQLite 对象设计 · {error:#}");
                        this.status.error = true;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn open_sqlite_design_part(
        &mut self,
        target: &TableTarget,
        name: &str,
        selection: (ItemGroup, Option<String>),
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if target.connection(self.database).is_none()
            || self.database.index() != self.database.connection_index(&target.connection)
        {
            return;
        }
        let table = object(name);
        self.open_database_table_mode(
            target.connection.clone(),
            table.clone(),
            TableMode::Structure,
            window,
            cx,
        );
        if let Some(page) = self.database.active_database_table_mut()
            && page.object == table
            && page.mode == TableMode::Structure
            && (!page.busy() || page.designer.is_none())
        {
            page.sqlite_design_object = Some(selection);
            page.apply_sqlite_design_object();
            page.refresh_grid(cx);
            cx.notify();
        }
    }

    pub(super) fn open_sqlite_item(
        &mut self,
        id: &str,
        section: &Section,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let table = object(name);
        if *section == Section::Views {
            self.open_database_table(id.into(), table, window, cx);
        } else if let Some(kind) = section.sqlite_kind() {
            self.show_object_definition(
                id,
                &table.label(),
                BrowseRequest::SqliteDefinition {
                    kind,
                    name: name.into(),
                },
                window,
                cx,
            );
        }
    }
}

impl DatabaseView<'_> {
    pub(super) fn sqlite_object_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        node: &Node,
        tree: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let selection = node.object.clone();
        let selected = selection.clone();
        let target = TableTarget::new(connection, &object(node.object.name()));
        let id = target.connection.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if tree {
                    this.database_actions().select_database_object(
                        id.clone(),
                        selected.clone(),
                        false,
                        window,
                        cx,
                    );
                } else if let Some(i) = this.database.connection_index(&id) {
                    this.database.connections[i].browse.catalog.list_selection =
                        Some(selected.clone());
                    this.database.objects_focus.focus(window, cx);
                    cx.notify();
                }
            }),
        )
        .context_menu(move |mut menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = target.connection(&entity.read(cx).database) else {
                return menu;
            };
            match &selection {
                Object::CatalogItem { section, .. } => {
                    if matches!(section, Section::Indexes | Section::Triggers) {
                        let t = target.clone();
                        let (label, kind) = if *section == Section::Indexes {
                            ("设计索引", SqliteObjectKind::Index)
                        } else {
                            ("设计触发器", SqliteObjectKind::Trigger)
                        };
                        menu = menu.item(tree_menu_item(
                            &view,
                            label,
                            assets::IconName::SquarePen,
                            move |this, w, cx| {
                                this.database_actions().open_sqlite_object_designer(
                                    t.clone(),
                                    kind,
                                    true,
                                    w,
                                    cx,
                                )
                            },
                        ));
                    }
                    if *section == Section::Views {
                        let t = target.clone();
                        menu = menu.item(tree_menu_item(
                            &view,
                            "打开视图",
                            assets::IconName::FolderOpen,
                            move |this, w, cx| {
                                if t.connection(&this.database).is_some() {
                                    this.database_actions().open_database_table(
                                        t.connection.clone(),
                                        t.table.clone(),
                                        w,
                                        cx,
                                    )
                                }
                            },
                        ));
                        let t = target.clone();
                        let object = selection.clone();
                        menu = menu.item(tree_menu_item(
                            &view,
                            "设计视图",
                            assets::IconName::SquarePen,
                            move |wb, w, cx| {
                                wb.database_actions().catalog_definition(
                                    &t.connection,
                                    object.clone(),
                                    true,
                                    w,
                                    cx,
                                )
                            },
                        ));
                        let t = target.clone();
                        let object = selection.clone();
                        menu = menu.item(
                            tree_menu_item(
                                &view,
                                "删除视图",
                                assets::IconName::Trash,
                                move |wb, w, cx| {
                                    wb.database_actions().confirm_drop_catalog_object(
                                        &t.connection,
                                        object.clone(),
                                        w,
                                        cx,
                                    )
                                },
                            )
                            .disabled(!target.can_change(connection)),
                        );
                    }
                    if let Some(kind) = section.sqlite_kind() {
                        menu = menu.item(target.sqlite_definition_item(&view, kind));
                    }
                    menu
                }
                Object::Folder { section, .. } => {
                    if *section == Section::Views {
                        return menu
                            .item(connection.catalog_create_item(
                                &view,
                                "main",
                                None,
                                CatalogClass::View,
                            ))
                            .item(
                                connection
                                    .catalog_list_refresh_item(&view, Some(selection.clone())),
                            );
                    }
                    connection.sqlite_section_actions(&view, menu, section)
                }
                Object::Database(_) => {
                    connection.sqlite_section_actions(&view, menu, &Section::Tables)
                }
                _ => menu,
            }
        })
        .into_any_element()
    }
}
