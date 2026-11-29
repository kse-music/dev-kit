#[cfg(test)]
mod tests;

use super::*;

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
                if target.connection(this).is_some() {
                    this.show_object_definition(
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
        menu.item(self.new_query_item(view, "main"))
            .item(self.sql_script_item(view, database))
            .item(self.catalog_refresh_item(view, database))
    }

    pub(super) fn sqlite_section_actions(
        &self,
        view: &WeakEntity<Workbench>,
        mut menu: PopupMenu,
        section: &Section,
    ) -> PopupMenu {
        if *section == Section::Queries {
            return self.sqlite_database_menu(view, menu, Some("main"));
        }
        let (label, sql) = match section {
            Section::Tables => (
                "新建表…",
                "CREATE TABLE new_table (\n    id INTEGER PRIMARY KEY,\n    name TEXT\n);",
            ),
            Section::Indexes => (
                "新建索引…",
                "CREATE INDEX new_index ON table_name (column_name);",
            ),
            Section::Triggers => (
                "新建触发器…",
                "CREATE TRIGGER new_trigger AFTER INSERT ON table_name\nBEGIN\n    -- 填写触发时执行的语句\nEND;",
            ),
            _ => return menu,
        };
        let target = TableTarget::new(self, &object(""));
        let read_only = matches!(&self.profile.config,ConnectionConfig::Sqlite(s) if s.read_only);
        menu = menu.item(
            tree_menu_item(
                view,
                label,
                assets::IconName::FilePlus,
                move |this, w, cx| {
                    if target.connection(this).is_some() {
                        this.new_database_query_with_text(
                            &target.connection,
                            "main",
                            None,
                            sql.to_owned(),
                            w,
                            cx,
                        );
                    }
                },
            )
            .disabled(read_only),
        );
        let id = self.profile.id.clone();
        let folder = Object::Folder {
            database: "main".into(),
            section: section.clone(),
        };
        menu.item(tree_menu_item(
            view,
            "刷新",
            assets::IconName::RefreshCw,
            move |this, w, cx| this.load_database_catalog(id.clone(), Some(folder.clone()), w, cx),
        ))
    }
}

impl Workbench {
    pub(super) fn open_sqlite_item(
        &mut self,
        id: &str,
        section: &Section,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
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

    pub(super) fn sqlite_object_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        node: &Node,
        tree: bool,
        cx: &mut Context<Self>,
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
                    this.toggle_database_object(id.clone(), selected.clone(), false, window, cx);
                } else if let Some(i) = this.database.connection_index(&id) {
                    this.database.connections[i].browse.list_selection = Some(selected.clone());
                    this.database.objects_focus.focus(window, cx);
                    cx.notify();
                }
            }),
        )
        .context_menu(move |mut menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = target.connection(entity.read(cx)) else {
                return menu;
            };
            match &selection {
                Object::CatalogItem { section, .. } => {
                    if *section == Section::Views {
                        let t = target.clone();
                        menu = menu.item(tree_menu_item(
                            &view,
                            "打开视图",
                            assets::IconName::FolderOpen,
                            move |this, w, cx| {
                                if t.connection(this).is_some() {
                                    this.open_database_table(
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
                            &view, "设计视图", assets::IconName::SquarePen,
                            move |wb, w, cx| wb.catalog_definition(&t.connection, object.clone(), true, w, cx),
                        ).disabled(matches!(&connection.profile.config, ConnectionConfig::Sqlite(file) if file.read_only)));
                        let t = target.clone();
                        let object = selection.clone();
                        menu = menu.item(tree_menu_item(
                            &view, "删除视图", assets::IconName::Trash,
                            move |wb, w, cx| wb.confirm_drop_catalog_object(&t.connection, object.clone(), w, cx),
                        ).disabled(!target.can_change(connection)));
                    }
                    if let Some(kind) = section.sqlite_kind() {
                        menu = menu.item(target.sqlite_definition_item(&view, kind));
                    }
                    menu
                }
                Object::Folder { section, .. } => {
                    if *section == Section::Views {
                        let id = target.connection.clone();
                        let folder = selection.clone();
                        return menu.item(connection.catalog_create_item(&view, "main", None, CatalogClass::View))
                            .item(tree_menu_item(&view, "刷新", assets::IconName::RefreshCw, move |wb, w, cx| {
                                wb.load_database_catalog(id.clone(), Some(folder.clone()), w, cx);
                            }));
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
