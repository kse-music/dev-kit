mod designer;
pub(super) use designer::{CollectionDesigner, NewCollectionDraft, SAMPLE_PART};
#[cfg(test)]
mod tests;

use super::*;
use devkit::database::catalog::mongo::{self, Find, Format, Operation};
use gpui_kit::component::WindowExt;
use serde_json::{Map, Value, json};
use std::collections::HashSet;

pub(super) fn system_database(name: &str) -> bool {
    matches!(name, "admin" | "config" | "local")
}

pub(super) fn document_fields(mut data: ResultSet) -> ResultSet {
    let documents: Vec<Map<String, Value>> = data
        .rows
        .iter()
        .map(|row| {
            let Some(Cell::Text(text)) = row.first() else {
                return Map::new();
            };
            serde_json::from_str(text).unwrap_or_default()
        })
        .collect();
    let mut fields = HashSet::new();
    let mut columns = vec!["_id".to_owned()];
    for key in documents
        .iter()
        .flat_map(Map::keys)
        .filter(|key| key.as_str() != "_id")
    {
        if fields.insert(key) {
            columns.push(key.clone());
        }
    }
    data.rows = documents
        .iter()
        .map(|document| {
            columns
                .iter()
                .map(|key| match document.get(key) {
                    None => Cell::Text("—".into()),
                    Some(Value::Null) => Cell::Null,
                    Some(Value::String(text)) => Cell::Text(text.clone()),
                    Some(value) => Cell::Text(mongo_field_text(value)),
                })
                .collect()
        })
        .collect();
    data.columns = columns;
    data
}

fn mongo_field_text(value: &Value) -> String {
    if let Some(object) = value.as_object().filter(|object| object.len() == 1) {
        let (key, inner) = object.iter().next().unwrap();
        if matches!(
            key.as_str(),
            "$oid" | "$numberInt" | "$numberLong" | "$numberDouble" | "$numberDecimal"
        ) && let Some(text) = inner.as_str()
        {
            return text.into();
        }
        if key == "$date"
            && let Some(milliseconds) = inner
                .get("$numberLong")
                .and_then(Value::as_str)
                .and_then(|value| value.parse().ok())
            && let Some(date) = chrono::DateTime::from_timestamp_millis(milliseconds)
        {
            return date.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        }
    }
    value.to_string()
}

fn field_filter(field: &str, value: Option<&Value>) -> Value {
    let condition = match value {
        None => json!({ "$exists": false }),
        Some(Value::Null) => json!({ "$eq": null, "$exists": true }),
        Some(value) => json!({ "$eq": value }),
    };
    json!({ (field): condition })
}

impl DatabaseConnection {
    pub(super) fn mongo_sections(&self, database: &str, objects: Vec<Node>) -> Vec<Node> {
        let (views, collections): (Vec<_>, Vec<_>) = objects
            .into_iter()
            .partition(|node| node.details.first().is_some_and(|kind| kind == "view"));
        [
            (Section::Collections, collections),
            (Section::Views, views),
            (Section::Functions, Vec::new()),
            (Section::Queries, self.query_nodes(database)),
        ]
        .into_iter()
        .map(|(section, children)| {
            let loaded = section != Section::Functions;
            let mut folder = Node::new(Object::Folder {
                database: database.into(),
                section,
            });
            folder.loaded = loaded;
            folder.children = children;
            folder
        })
        .collect()
    }

    fn mongo_type(&self, table: &TableRef) -> Option<&str> {
        if self.profile.config.kind() != DriverKind::Mongodb {
            return None;
        }
        let node = Node::find(&self.browse.nodes, &Object::Table(table.clone()))?;
        Some(node.details.first().map_or("", String::as_str))
    }

    pub(super) fn mongo_is_view(&self, table: &TableRef) -> bool {
        self.mongo_type(table) == Some("view")
    }

    fn mongo_catalog_actions(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        object: &Object,
    ) -> PopupMenu {
        let (database, class) = match object {
            Object::Table(table) => (&table.database, CatalogClass::View),
            Object::CatalogItem { database, .. } => (database, CatalogClass::Function),
            _ => return menu,
        };
        let id = self.profile.id.clone();
        let item = object.clone();
        let writable = self.can_create_catalog_object();
        let design = tree_menu_item(
            view,
            &format!("设计{}", class.label()),
            assets::IconName::SquarePen,
            move |wb, w, cx| {
                wb.design_mongo_catalog(&id, item.clone(), w, cx);
            },
        )
        .disabled(!writable);
        let id = self.profile.id.clone();
        let item = object.clone();
        let drop = tree_menu_item(
            view,
            &format!("删除{}", class.label()),
            assets::IconName::Trash,
            move |wb, w, cx| {
                wb.confirm_drop_catalog_object(&id, item.clone(), w, cx);
            },
        )
        .disabled(!writable);
        menu.item(design)
            .item(self.catalog_create_item(view, database, None, class))
            .item(drop)
    }

    pub(super) fn mongo_collection_can_change(&self, table: &TableRef) -> bool {
        !table.name.starts_with("system.")
            && matches!(self.mongo_type(table), Some("collection" | ""))
    }

    pub(super) fn mongo_connection_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
    ) -> PopupMenu {
        let target = TableTarget::new(self, &mongo_target("", ""));
        let show_system = !self.browse.mongo_show_system;
        self.mongo_create_database_item(view, menu.separator())
            .item(self.new_query_item(view, &self.profile.config.database()))
            .item(
                tree_menu_item(
                    view,
                    if show_system {
                        "显示系统数据库"
                    } else {
                        "隐藏系统数据库"
                    },
                    if show_system {
                        assets::IconName::Eye
                    } else {
                        assets::IconName::EyeOff
                    },
                    move |this, _, cx| {
                        if target.connection(this).is_some()
                            && let Some(index) = this.database.connection_index(&target.connection)
                        {
                            this.database.connections[index].browse.mongo_show_system = show_system;
                            cx.notify();
                        }
                    },
                )
                .disabled(!self.main.connected),
            )
            .item(self.catalog_refresh_item(view, None))
    }

    pub(super) fn mongo_database_menu(
        &self,
        view: &WeakEntity<Workbench>,
        database: &str,
        menu: PopupMenu,
    ) -> PopupMenu {
        let target = TableTarget::new(self, &mongo_target(database, ""));
        let drop_target = target.clone();
        let detail = format!(
            "{} · {database}\n将永久删除此数据库及其中的集合、文档和索引。",
            self.profile.name
        );
        self.mongo_create_database_item(view, menu.separator())
            .item(
                tree_menu_item(
                    view,
                    "删除数据库",
                    assets::IconName::Trash,
                    move |this, window, cx| {
                        let operation = Operation::DropDatabase(drop_target.table.database.clone());
                        this.confirm_mongo_operation(
                            drop_target.clone(),
                            operation,
                            "删除数据库",
                            detail.clone(),
                            window,
                            cx,
                        );
                    },
                )
                .disabled(
                    system_database(database)
                        || self.working()
                        || self
                            .browse
                            .tables
                            .iter()
                            .any(|table| table.object.database == database && table.pending())
                        || self
                            .browse
                            .new_collections
                            .values()
                            .any(|draft| draft.database == database),
                ),
            )
            .item(self.mongo_query_item(view, database.to_owned()))
            .separator()
            .item(self.mongo_create_collection_item(view, database))
            .item(self.mongo_refresh_item(view, database))
    }

    fn mongo_create_database_item(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
    ) -> PopupMenu {
        let target = TableTarget::new(self, &mongo_target("", ""));
        menu.item(
            tree_menu_item(
                view,
                "新建数据库…",
                assets::IconName::Database,
                move |this, window, cx| {
                    this.prompt_mongo_create_database(target.clone(), window, cx);
                },
            )
            .disabled(!self.main.connected || self.browse.working()),
        )
    }

    fn mongo_query_item(&self, view: &WeakEntity<Workbench>, database: String) -> PopupMenuItem {
        let target = TableTarget::new(self, &mongo_target(&database, ""));
        tree_menu_item(
            view,
            "新建查询",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                if target
                    .connection(this)
                    .is_some_and(|c| !c.browse.changing_object(&target.table))
                {
                    this.new_sql_query(&target.connection, &database, window, cx);
                }
            },
        )
    }

    fn mongo_create_collection_item(
        &self,
        view: &WeakEntity<Workbench>,
        database: &str,
    ) -> PopupMenuItem {
        let target = TableTarget::new(self, &mongo_target(database, ""));
        tree_menu_item(
            view,
            "新建集合",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                this.open_new_collection_design(&target, window, cx);
            },
        )
        .disabled(!self.catalog_scope_ready(Some(database)))
    }

    fn mongo_refresh_item(&self, view: &WeakEntity<Workbench>, database: &str) -> PopupMenuItem {
        let target = TableTarget::new(self, &mongo_target(database, ""));
        tree_menu_item(
            view,
            "刷新",
            assets::IconName::RefreshCw,
            move |this, window, cx| {
                if target.connection(this).is_some_and(|c| !c.browse.working()) {
                    this.refresh_mongo_database(
                        &target.connection,
                        &target.table.database,
                        window,
                        cx,
                    );
                }
            },
        )
        .disabled(!self.catalog_scope_ready(Some(database)))
    }
}

impl TableTarget {
    pub(super) fn mongo_view_menu(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        menu: PopupMenu,
    ) -> PopupMenu {
        let object = Object::Table(self.table.clone());
        connection
            .mongo_catalog_actions(view, menu.separator(), &object)
            .item(self.mongo_file_item(view, connection, false))
            .item(connection.mongo_refresh_item(view, &self.table.database))
    }

    pub(super) fn mongo_regular_collection_menu(
        &self,
        view: &WeakEntity<Workbench>,
        entity: &Entity<Workbench>,
        surface: TableSurface,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        use assets::IconName as I;
        use devkit::database::catalog::TableChange;
        let Some(connection) = self.connection(entity.read(cx)) else {
            return menu;
        };
        let import = self.mongo_file_item(view, connection, true);
        let export = self.mongo_file_item(view, connection, false);
        let sample = self.mongo_structure_item(
            view,
            connection,
            SAMPLE_PART,
            "查看样本字段",
            I::TableProperties,
        );
        let refresh = connection.mongo_refresh_item(view, &self.table.database);
        let ready =
            connection.catalog_scope_ready(Some(&self.table.database)) && connection.can_manage(cx);
        let writable = self.can_change(connection);
        let mutable = writable && connection.mongo_collection_can_change(&self.table);
        let open = self.clone();
        let rename = self.clone();
        let copy = self.clone();
        let copy_view = view.clone();
        let name = self.table.name.clone();
        let mut menu = menu
            .item(tree_menu_item(
                view,
                "打开集合",
                I::FolderOpen,
                move |this, window, cx| {
                    if open.connection(this).is_some() {
                        this.database.active = Some(open.connection.clone());
                        this.open_database_table_mode(
                            open.connection.clone(),
                            open.table.clone(),
                            TableMode::Data,
                            window,
                            cx,
                        );
                    }
                },
            ))
            .item(self.mongo_structure_item(view, connection, 0, "设计集合", I::SquarePen))
            .item(connection.mongo_create_collection_item(view, &self.table.database));
        for (label, icon, change) in [
            ("删除集合", I::Trash, TableChange::Drop),
            ("清空集合", I::Eraser, TableChange::Truncate),
        ] {
            let target = self.clone();
            let deleting = change == TableChange::Drop;
            menu = menu.item(
                tree_menu_item(view, label, icon, move |this, window, cx| {
                    this.prompt_table_change(target.clone(), change.clone(), window, cx);
                })
                .when(deleting, |item| item.action(Box::new(DeleteDatabaseTable)))
                .disabled(!mutable),
            );
        }
        let menu = menu
            .submenu("复制集合", window, cx, move |mut menu, _, _| {
                for (label, only_structure) in [("结构和数据", false), ("仅结构", true)] {
                    let target = copy.clone();
                    menu = menu.item(
                        tree_menu_item(&copy_view, label, I::Copy, move |this, window, cx| {
                            let name = format!("{}_copy", target.table.name);
                            let change = if only_structure {
                                TableChange::CopyCollectionStructure(name)
                            } else {
                                TableChange::Copy(name)
                            };
                            this.prompt_table_change(target.clone(), change, window, cx);
                        })
                        .disabled(!mutable),
                    );
                }
                menu
            })
            .item(
                tree_menu_item(
                    view,
                    "重命名集合",
                    I::SquarePen,
                    move |this, window, cx| {
                        this.start_table_rename(rename.clone(), surface, window, cx);
                    },
                )
                .action(Box::new(RenameDatabaseTable))
                .disabled(!mutable),
            )
            .separator()
            .item(import)
            .item(export)
            .item(sample);
        self.maintenance_menu(view, DriverKind::Mongodb, menu, ready, writable, window, cx)
            .separator()
            .item(tree_menu_item(
                view,
                "复制名称",
                I::Copy,
                move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(name.clone()));
                },
            ))
            .item(refresh)
    }

    fn mongo_file_item(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        import: bool,
    ) -> PopupMenuItem {
        let target = self.clone();
        tree_menu_item(
            view,
            if import {
                "导入数据…"
            } else {
                "导出数据…"
            },
            if import {
                assets::IconName::Upload
            } else {
                assets::IconName::Download
            },
            move |this, window, cx| {
                this.choose_mongo_format(target.clone(), import, window, cx);
            },
        )
        .disabled(
            !self.can_change(connection)
                || (import && !connection.mongo_collection_can_change(&self.table)),
        )
    }
}

pub(super) fn mongo_target(database: &str, name: &str) -> TableRef {
    TableRef {
        database: database.into(),
        schema: None,
        name: name.into(),
    }
}

enum MongoOperationCompletion {
    Default,
    CloseDesign,
    Transfer(WeakEntity<transfer::TransferWizard>),
}

impl Workbench {
    pub(super) fn mongo_create_collection_toolbar(
        &self,
        connection: &DatabaseConnection,
        object: &Object,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if connection.profile.config.kind() != DriverKind::Mongodb {
            return None;
        }
        let database = match object {
            Object::Database(database)
            | Object::Folder {
                database,
                section: Section::Collections,
            } => database,
            _ => return None,
        };
        let target = TableTarget::new(connection, &mongo_target(database, ""));
        Some(
            super::designer::designer_toolbar(Palette::new(self.workspace.dark))
                .child(
                    Button::new("mongo-new-collection")
                        .small()
                        .ghost()
                        .icon(Icon::new(assets::IconName::CirclePlus))
                        .label(tr("新建集合"))
                        .disabled(!connection.catalog_scope_ready(Some(database)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_new_collection_design(&target, window, cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub(super) fn mongo_function_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        object: &Object,
        surface: TableSurface,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = connection.profile.id.clone();
        let selection_id = id.clone();
        let object = object.clone();
        let selection = object.clone();
        let view = cx.entity().downgrade();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |wb, _, w, cx| {
                surface.focus(&wb.database).focus(w, cx);
                if matches!(surface, TableSurface::Tree) {
                    wb.toggle_database_object(
                        selection_id.clone(),
                        selection.clone(),
                        false,
                        w,
                        cx,
                    );
                } else if let Some(index) = wb.database.connection_index(&selection_id) {
                    wb.database.connections[index].browse.list_selection = Some(selection.clone());
                    cx.notify();
                }
            }),
        )
        .context_menu(move |menu, _, cx| {
            let Some(wb) = view.upgrade() else {
                return menu;
            };
            let wb = wb.read(cx);
            let Some(index) = wb.database.connection_index(&id) else {
                return menu;
            };
            wb.database.connections[index].mongo_catalog_actions(&view, menu, &object)
        })
        .into_any_element()
    }

    pub(super) fn design_mongo_catalog(
        &mut self,
        id: &str,
        object: Object,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_owned();
        match object {
            Object::Table(table) => {
                let connection = id.clone();
                self.load_catalog_definition(
                    &id,
                    BrowseRequest::Mongo(Operation::ViewDefinition(table.clone())),
                    w,
                    cx,
                    |reply| match reply {
                        BrowseReply::MongoViewDefinition { source, pipeline } => {
                            Ok((source, pipeline))
                        }
                        _ => anyhow::bail!("数据库返回了不匹配的视图定义"),
                    },
                    move |wb, (source, pipeline), w, cx| {
                        wb.open_catalog_editor(
                            &connection,
                            table,
                            CatalogClass::View,
                            Some(pipeline),
                            Some(source),
                            w,
                            cx,
                        );
                    },
                );
            }
            Object::CatalogItem {
                database,
                section: Section::Functions,
                name,
                ..
            } => {
                let table = mongo_target(&database, &name);
                let connection = id.clone();
                self.load_object_sql(
                    &id,
                    BrowseRequest::Mongo(Operation::FunctionDefinition(table.clone())),
                    w,
                    cx,
                    move |wb, code, w, cx| {
                        wb.open_catalog_editor(
                            &connection,
                            table,
                            CatalogClass::Function,
                            Some(code),
                            None,
                            w,
                            cx,
                        );
                    },
                );
            }
            _ => {}
        }
    }

    pub(super) fn mongo_folder_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        object: &Object,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let database = match object {
            Object::Database(database)
            | Object::Folder {
                database,
                section: Section::Collections | Section::Views | Section::Functions,
            } => database.clone(),
            _ => return row.into_any_element(),
        };
        let target = TableTarget::new(connection, &mongo_target(&database, ""));
        let views = matches!(
            object,
            Object::Folder {
                section: Section::Views,
                ..
            }
        );
        let view = cx.entity().downgrade();
        let functions = matches!(
            object,
            Object::Folder {
                section: Section::Functions,
                ..
            }
        );
        let folder = object.clone();
        row.context_menu(move |menu, _, cx| {
            let Some(workbench) = view.upgrade() else {
                return menu;
            };
            let Some(connection) = target.connection(workbench.read(cx)) else {
                return menu;
            };
            let create = if views {
                connection.catalog_create_item(&view, &database, None, CatalogClass::View)
            } else if functions {
                connection.catalog_create_item(&view, &database, None, CatalogClass::Function)
            } else {
                connection.mongo_create_collection_item(&view, &database)
            };
            let refresh = if functions {
                let id = target.connection.clone();
                let folder = folder.clone();
                tree_menu_item(
                    &view,
                    "刷新",
                    assets::IconName::RefreshCw,
                    move |wb, w, cx| {
                        wb.load_database_catalog(id.clone(), Some(folder.clone()), w, cx);
                    },
                )
                .disabled(!connection.main.connected)
            } else {
                connection.mongo_refresh_item(&view, &database)
            };
            menu.item(create).item(refresh)
        })
        .into_any_element()
    }

    fn prompt_mongo_create_database(
        &mut self,
        target: TableTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        object_form(
            "新建数据库",
            format!(
                "{} · 创建首个集合后，数据库会显示在目录中。",
                connection.profile.name
            ),
            vec![
                ("mongo-database-name", "数据库名", String::new()),
                ("mongo-collection-name", "首个集合名", String::new()),
            ],
            false,
            move |this, mut values, _, window, cx| {
                let name = values.pop().unwrap();
                let database = values.pop().unwrap();
                mongo::database_name(&database)?;
                mongo::collection_name(&name)?;
                let table = mongo_target(&database, &name);
                this.run_mongo_operation(
                    target.clone(),
                    Operation::CreateDatabase(table),
                    "新建数据库",
                    window,
                    cx,
                )
            },
            window,
            cx,
        );
    }

    fn refresh_mongo_database(
        &mut self,
        id: &str,
        database: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let object = Object::Database(database.into());
        if let Some(index) = self.database.connection_index(id)
            && let Some(node) =
                Node::find_mut(&mut self.database.connections[index].browse.nodes, &object)
        {
            node.expanded = true;
            self.load_database_catalog(id.into(), Some(object), window, cx);
        }
    }

    fn confirm_mongo_operation(
        &mut self,
        target: TableTarget,
        operation: Operation,
        label: &'static str,
        detail: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.database.table_change_prompt || target.connection(self).is_none() {
            return;
        }
        let answer = dialogs::confirm(label, detail, Some("取消"), label, window, cx);
        self.database.table_change_prompt = true;
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await.unwrap_or(false);
            let _ = view.update_in(cx, |this, window, cx| {
                this.database.table_change_prompt = false;
                if confirmed
                    && let Err(error) =
                        this.run_mongo_operation(target, operation, label, window, cx)
                {
                    this.status = format!("{label} · {error:#}");
                    this.status_error = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn run_mongo_transfer(
        &mut self,
        target: TableTarget,
        import: bool,
        path: PathBuf,
        format: Format,
        wizard: WeakEntity<transfer::TransferWizard>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let table = target.table.clone();
        let (operation, label) = match (import, format) {
            (true, Format::Json) => (
                Operation::Import {
                    table,
                    path,
                    format,
                },
                "导入 JSON",
            ),
            (true, Format::Csv) => (
                Operation::Import {
                    table,
                    path,
                    format,
                },
                "导入 CSV",
            ),
            (false, Format::Json) => (
                Operation::Export {
                    table,
                    path,
                    format,
                },
                "导出 JSON",
            ),
            (false, Format::Csv) => (
                Operation::Export {
                    table,
                    path,
                    format,
                },
                "导出 CSV",
            ),
        };
        self.run_mongo_operation_with_status(
            target,
            operation,
            label,
            MongoOperationCompletion::Transfer(wizard),
            window,
            cx,
        )
    }

    fn run_mongo_operation(
        &mut self,
        target: TableTarget,
        operation: Operation,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        self.run_mongo_operation_with_status(
            target,
            operation,
            label,
            MongoOperationCompletion::Default,
            window,
            cx,
        )
    }

    fn run_mongo_design_save(
        &mut self,
        target: TableTarget,
        operation: Operation,
        label: &'static str,
        close_after_save: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let completion = if close_after_save {
            MongoOperationCompletion::CloseDesign
        } else {
            MongoOperationCompletion::Default
        };
        self.run_mongo_operation_with_status(target, operation, label, completion, window, cx)
    }

    fn run_mongo_operation_with_status(
        &mut self,
        target: TableTarget,
        operation: Operation,
        label: &'static str,
        completion: MongoOperationCompletion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let connection = target
            .connection(self)
            .context("连接已关闭或已重新打开，请重新选择目标")?;
        anyhow::ensure!(
            target.available(
                connection,
                matches!(&operation, Operation::SaveCollectionDesign { .. })
            ),
            "请等待操作完成，并先提交或撤销暂存改动"
        );
        let creation_key = if let Operation::CreateCollectionDesign { table, .. } = &operation {
            let DatabasePage::NewCollection(key) = connection.browse.page else {
                anyhow::bail!("请重新打开集合设计页");
            };
            anyhow::ensure!(
                connection
                    .browse
                    .new_collections
                    .get(&key)
                    .is_some_and(|draft| !draft.saving && draft.database == table.database)
                    && table.database == target.table.database,
                "集合设计的目标数据库已变更"
            );
            Some(key)
        } else {
            None
        };
        match &operation {
            Operation::DropDatabase(database) => anyhow::ensure!(
                !connection.working()
                    && !connection
                        .browse
                        .tables
                        .iter()
                        .any(|table| table.object.database == *database && table.pending())
                    && !connection
                        .browse
                        .catalog_editors
                        .values()
                        .any(|editor| editor.table.database == *database)
                    && !connection
                        .browse
                        .new_collections
                        .values()
                        .any(|draft| draft.database == *database),
                "请等待操作完成、处理暂存改动并关闭数据库中的对象编辑器"
            ),
            Operation::CreateIndex { table, .. }
            | Operation::DropIndex { table, .. }
            | Operation::SaveCollectionDesign { table, .. }
            | Operation::Import { table, .. } => anyhow::ensure!(
                connection.mongo_collection_can_change(table),
                "请重新选择可编辑的集合"
            ),
            Operation::Export { table, .. } => anyhow::ensure!(
                connection.mongo_type(table).is_some(),
                "请刷新并重新选择要导出的集合或视图"
            ),
            _ => {}
        }
        let response = connection
            .browse
            .session
            .as_ref()
            .context("浏览会话已关闭")?
            .load(BrowseRequest::Mongo(operation.clone()))?;
        let index = self.database.connection_index(&target.connection).unwrap();
        let browse = &mut self.database.connections[index].browse;
        browse.changing_table = Some(target.table.clone());
        if let Some(key) = creation_key {
            let draft = browse.new_collections.get_mut(&key).unwrap();
            draft.saving = true;
            draft.error = None;
        }
        for table in &mut browse.tables {
            if table.object == target.table
                || matches!(&operation, Operation::DropDatabase(database) if *database == table.object.database)
            {
                table.busy = true;
            }
        }
        self.status = format!("正在{label}…");
        self.status_error = false;
        let close_after_save = matches!(completion, MongoOperationCompletion::CloseDesign);
        let wizard = match completion {
            MongoOperationCompletion::Transfer(wizard) => Some(wizard),
            _ => None,
        };
        cx.spawn_in(window, async move |view, cx| {
            let reply = response.await.context("后台线程意外结束，请刷新核对结果").and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this.database.connection_index(&target.connection).filter(|&i| this.database.connections[i].generation == target.generation) else { return; };
                let connection = &mut this.database.connections[index];
                let browse = &mut connection.browse;
                browse.changing_table = None;
                for table in &mut browse.tables {
                    if table.object == target.table || matches!(&operation, Operation::DropDatabase(database) if *database == table.object.database) {
                        table.busy = false;
                    }
                }
                match reply {
                    Ok(BrowseReply::TableChanged) => this.status = format!("{label}完成"),
                    Ok(BrowseReply::MongoTransferred(count)) if matches!(&operation, Operation::Import { .. } | Operation::Export { .. }) => this.status = format!("{label}完成 · {count} 个文档"),
                    Ok(BrowseReply::MongoCollectionIndexFailed(message)) if creation_key.is_some() => {
                        let draft = browse.new_collections.get_mut(&creation_key.unwrap()).unwrap();
                        draft.saving = false;
                        draft.error = Some(message.clone());
                        this.status = message;
                        this.status_error = true;
                        this.refresh_mongo_database(&target.connection, &target.table.database, window, cx);
                        cx.notify();
                        return;
                    }
                    other => {
                        let error = other.err().unwrap_or_else(|| anyhow::anyhow!("MongoDB 返回了不匹配的结果"));
                        this.status = if matches!(operation, Operation::Import { .. }) {
                            format!("{label} · {error}")
                        } else {
                            format!("{label} · {error:#}")
                        };
                        this.status_error = true;
                        if let Some(draft) = creation_key.and_then(|key| browse.new_collections.get_mut(&key)) {
                            draft.saving = false;
                            draft.error = Some(this.status.clone());
                        }
                        if let Some(table) = browse.tables.iter_mut().find(|table| table.object == target.table) {
                            table.error = Some(this.status.clone());
                            if matches!(&operation, Operation::SaveCollectionDesign { .. })
                                && let Some(designer) = &mut table.mongo_designer {
                                designer.needs_refresh = true;
                                table.error = Some(format!("{}。请关闭并重新打开集合设计，核对服务端结果。", this.status));
                            }
                        }
                        transfer::wizard_finished(wizard.as_ref(), true, &this.status, cx);
                        cx.notify();
                        return;
                    }
                }
                this.status_error = false;
                transfer::wizard_finished(wizard.as_ref(), false, &this.status, cx);
                match operation {
                    Operation::DropDatabase(database) => {
                        for i in (0..browse.tables.len()).rev() {
                            if browse.tables[i].object.database == database {
                                browse.remove_table_tab(i);
                            }
                        }
                        connection.query_tabs.retain(|query, _| connection.drafts[query].database != database);
                        connection.drafts.retain(|query, draft| {
                            if draft.database != database { return true; }
                            if let Some(saved) = connection.saved_queries.get(query) {
                                *draft = saved.clone();
                                true
                            } else {
                                false
                            }
                        });
                        if let DatabasePage::Query(Some(query)) = browse.page
                            && !connection.query_tabs.contains_key(&query)
                        {
                            browse.page = DatabasePage::Objects;
                        }
                        this.load_database_catalog(target.connection, None, window, cx);
                    }
                    Operation::CreateDatabase(_) => this.load_database_catalog(target.connection, None, window, cx),
                    Operation::Create(table) => this.refresh_mongo_database(&target.connection, &table.database, window, cx),
                    Operation::CreateCollectionDesign { table, .. } => {
                        let key = creation_key.unwrap();
                        let active = browse.page == DatabasePage::NewCollection(key)
                            && this.database.active.as_deref() == Some(target.connection.as_str());
                        let tab_order = browse.new_collections.get(&key).map(|draft| draft.tab_order);
                        browse.remove_new_collection(key);
                        if active {
                            if close_after_save {
                                this.database.focus(window, cx);
                            } else {
                                this.open_database_table_at(target.connection.clone(), table.clone(), TableMode::Structure, tab_order, window, cx);
                            }
                        }
                        this.refresh_mongo_database(&target.connection, &table.database, window, cx);
                    }
                    Operation::SaveCollectionDesign { table, .. } => {
                        if let Some(i) = browse.tables.iter().position(|page| page.object == table) {
                            if close_after_save {
                                let active = browse.page == DatabasePage::Table(i)
                                    && this.database.active.as_deref() == Some(target.connection.as_str());
                                browse.remove_table_tab(i);
                                if active {
                                    this.database.focus(window, cx);
                                }
                            } else {
                                browse.tables[i].mongo_designer = None;
                                browse.tables[i].mongo_options = None;
                            }
                        }
                        if !close_after_save {
                            this.load_database_table(target.connection, table, TableMode::Structure, 0, window, cx);
                        }
                    }
                    Operation::CreateIndex { table, .. } | Operation::DropIndex { table, .. } => {
                        this.load_database_table(target.connection, table, TableMode::Structure, 0, window, cx);
                    }
                    Operation::Import { table, .. } => {
                        this.load_database_table(target.connection, table, TableMode::Data, 0, window, cx);
                    }
                    Operation::Export { .. }
                    | Operation::DesignCollection(_)
                    | Operation::ViewDefinition(_)
                    | Operation::SaveView { .. }
                    | Operation::PreviewView { .. }
                    | Operation::ListFunctions(_)
                    | Operation::FunctionDefinition(_)
                    | Operation::SaveFunction { .. }
                    | Operation::DropFunction(_) => {}
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
        Ok(())
    }

    pub(super) fn mongo_document_toolbar(
        &self,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let document = table
            .grid
            .read(cx)
            .selected_cell()
            .and_then(|(row, _)| table.draft.as_ref()?.mongo_document(row))
            .map(str::to_owned);
        div()
            .flex()
            .gap_2()
            .items_center()
            .px_3()
            .pt_2()
            .children(
                [
                    (true, "mongo-field-grid", "字段表格"),
                    (false, "mongo-json-grid", "JSON 文档"),
                ]
                .into_iter()
                .map(|(fields, id, label)| {
                    Button::new(id)
                        .label(label)
                        .small()
                        .ghost()
                        .when(table.mongo_fields == fields, |button| button.primary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(index) = this.database.index() else {
                                return;
                            };
                            let browse = &mut this.database.connections[index].browse;
                            let Some(table) = browse
                                .active_table()
                                .and_then(|index| browse.tables.get_mut(index))
                            else {
                                return;
                            };
                            if table.mongo_fields != fields {
                                let row = table.grid.read(cx).selected_cell().map(|(row, _)| row);
                                table.mongo_fields = fields;
                                table.refresh_grid(cx);
                                if let Some(row) = row {
                                    table
                                        .grid
                                        .update(cx, |grid, cx| grid.set_selected_cell(row, 0, cx));
                                }
                                cx.notify();
                            }
                        }))
                }),
            )
            .child(
                Button::new("mongo-view-document")
                    .label(tr("查看文档…"))
                    .small()
                    .disabled(document.is_none() || table.busy)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let Some(document) = &document else {
                            return;
                        };
                        let editor = cx.new(|cx| {
                            EditorState::new(window, cx)
                                .language("json")
                                .default_value(document.clone())
                        });
                        window.open_dialog(cx, move |dialog, _, _| {
                            dialog.centered().title(tr("查看文档")).child(
                                div()
                                    .id("mongo-document-preview")
                                    .test_support()
                                    .h(px(360.))
                                    .child(Editor::new(&editor).readonly(true).size_full()),
                            )
                        });
                    })),
            )
            .into_any_element()
    }

    pub(super) fn mongo_find_toolbar(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(inputs) = &table.mongo_find_inputs else {
            return div().into_any_element();
        };
        let palette = Palette::new(self.workspace.dark);
        let target = TableTarget::new(connection, &table.object);
        let reset = target.clone();
        let token = table.token;
        let disabled = !target.can_change(connection);
        find_panel::find_surface(&palette)
            .child(
                find_panel::find_section("筛选条件", &palette).child(
                    div()
                        .id("mongo-find-filter")
                        .test_support()
                        .h(px(64.))
                        .border_1()
                        .border_color(palette.border)
                        .rounded_md()
                        .child(Editor::new(&inputs.filter).size_full().readonly(disabled)),
                ),
            )
            .child(
                find_panel::find_section("排序规则", &palette).child(
                    div()
                        .id("mongo-find-sort")
                        .test_support()
                        .h(px(42.))
                        .border_1()
                        .border_color(palette.border)
                        .rounded_md()
                        .child(Editor::new(&inputs.sort).size_full().readonly(disabled)),
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("mongo-find")
                            .small()
                            .primary()
                            .label(tr("应用筛选和排序"))
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let Some(find) =
                                    this.active_data_page(token).and_then(|(_, table)| {
                                        table
                                            .mongo_find_inputs
                                            .as_ref()
                                            .map(|inputs| inputs.read(cx))
                                    })
                                else {
                                    return;
                                };
                                if let Err(error) = find.documents() {
                                    if let Some(table) = this.active_database_table_mut() {
                                        table.error = Some(format!("{error:#}"));
                                        cx.notify();
                                    }
                                } else {
                                    this.apply_mongo_find(&target, find, window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new("mongo-find-reset")
                            .small()
                            .ghost()
                            .label(tr("清除"))
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.apply_mongo_find(&reset, Find::default(), window, cx);
                            })),
                    )
                    .child(
                        div()
                            .text_size(ui_px(11.))
                            .text_color(palette.muted)
                            .child("Extended JSON"),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn mongo_cell_find_menu(
        view: &WeakEntity<Workbench>,
        target: TableTarget,
        row: usize,
        field: String,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let this = entity.read(cx);
        let Some(connection) = target.connection(this) else {
            return menu;
        };
        let Some(table) = connection
            .browse
            .active_table()
            .and_then(|index| connection.browse.tables.get(index))
        else {
            return menu;
        };
        let find = table.mongo_find.clone().unwrap_or_default();
        let disabled = !target.can_change(connection);
        let modified = !find.filter.trim().is_empty() || !find.sort.trim().is_empty();
        let field_value = (table.mongo_fields && !field.starts_with('$') && !field.contains('.'))
            .then(|| table.draft.as_ref()?.mongo_document(row))
            .flatten()
            .and_then(|document| serde_json::from_str::<Map<String, Value>>(document).ok())
            .map(|document| field_filter(&field, document.get(&field)));
        let mut menu = menu;
        if let Some(field_value) = field_value {
            let filter_view = view.clone();
            let filter_target = target.clone();
            let selection = serde_json::from_str::<Value>(find.filter.trim())
                .ok()
                .filter(|value| value.as_object().is_some_and(|object| !object.is_empty()))
                .map_or_else(
                    || field_value.clone(),
                    |current| serde_json::json!({ "$and": [current, field_value] }),
                );
            let next = Find {
                filter: selection.to_string(),
                ..find.clone()
            };
            let filter = PopupMenu::build(window, cx, move |menu, _, _| {
                menu.item(tree_menu_item(
                    &filter_view,
                    "等于当前值",
                    assets::IconName::Search,
                    move |this, window, cx| {
                        this.apply_mongo_find(&filter_target, next.clone(), window, cx)
                    },
                ))
            });
            let sort_view = view.clone();
            let sort_target = target.clone();
            let sort = PopupMenu::build(window, cx, move |mut menu, _, _| {
                for (label, direction) in [("升序", 1), ("降序", -1)] {
                    let target = sort_target.clone();
                    let next = Find {
                        sort: serde_json::json!({ &field: direction }).to_string(),
                        ..find.clone()
                    };
                    menu = menu.item(tree_menu_item(
                        &sort_view,
                        label,
                        assets::IconName::Search,
                        move |this, window, cx| {
                            this.apply_mongo_find(&target, next.clone(), window, cx)
                        },
                    ));
                }
                menu
            });
            menu = menu
                .item(PopupMenuItem::submenu("筛选", filter).disabled(disabled))
                .item(PopupMenuItem::submenu("排序", sort).disabled(disabled));
        }
        menu.item(
            tree_menu_item(
                view,
                "移除所有筛选和排序",
                assets::IconName::Eraser,
                move |this, window, cx| this.apply_mongo_find(&target, Find::default(), window, cx),
            )
            .disabled(disabled || !modified),
        )
    }

    fn apply_mongo_find(
        &mut self,
        target: &TableTarget,
        find: Find,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target
            .connection(self)
            .is_some_and(|c| target.can_change(c))
        {
            if let Some(table) = self.active_database_table_mut()
                && table.object == target.table
            {
                table.show_find = true;
            }
            self.load_database_table_with_find(
                target.connection.clone(),
                target.table.clone(),
                TableMode::Data,
                0,
                Some(TableFind::Mongo(find)),
                window,
                cx,
            );
        }
    }
}
