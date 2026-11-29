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
                            .any(|table| table.object.database == database && table.pending()),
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
                    this.prompt_mongo_create(target.clone(), true, window, cx);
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
            "新建集合…",
            assets::IconName::FilePlus,
            move |this, window, cx| {
                this.prompt_mongo_create(target.clone(), false, window, cx);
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
    pub(super) fn mongo_collection_menu(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        menu: PopupMenu,
    ) -> PopupMenu {
        if connection.mongo_is_view(&self.table) {
            let object = Object::Table(self.table.clone());
            return connection
                .mongo_catalog_actions(view, menu.separator(), &object)
                .item(self.mongo_file_item(view, connection, false))
                .item(connection.mongo_refresh_item(view, &self.table.database));
        }
        let mutable = connection.mongo_collection_can_change(&self.table);
        let target = self.clone();
        menu.separator()
            .item(connection.mongo_create_collection_item(view, &self.table.database))
            .item(
                tree_menu_item(
                    view,
                    "管理索引",
                    assets::IconName::TableProperties,
                    move |this, window, cx| {
                        if target.connection(this).is_some()
                            && let Some(index) = this.database.connection_index(&target.connection)
                        {
                            this.database.active = Some(target.connection.clone());
                            this.database.selected_group = None;
                            this.open_database_table_mode(
                                target.connection.clone(),
                                target.table.clone(),
                                TableMode::Structure,
                                window,
                                cx,
                            );
                            let connection = &mut this.database.connections[index];
                            if let Some(index) = connection.browse.active_table()
                                && connection.browse.tables[index].object == target.table
                            {
                                connection.browse.tables[index].structure_index = 1;
                                connection.browse.tables[index].refresh_grid(cx);
                                cx.notify();
                            }
                        }
                    },
                )
                .disabled(!mutable),
            )
            .item(self.mongo_file_item(view, connection, true))
            .item(self.mongo_file_item(view, connection, false))
            .item(connection.mongo_refresh_item(view, &self.table.database))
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

fn mongo_target(database: &str, name: &str) -> TableRef {
    TableRef {
        database: database.into(),
        schema: None,
        name: name.into(),
    }
}

impl Workbench {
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

    fn prompt_mongo_create(
        &mut self,
        target: TableTarget,
        new_database: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let mut fields = Vec::new();
        if new_database {
            fields.push(("mongo-database-name", "数据库名", String::new()));
        }
        fields.push((
            "mongo-collection-name",
            if new_database {
                "首个集合名"
            } else {
                "集合名"
            },
            String::new(),
        ));
        let (label, detail) = if new_database {
            (
                "新建数据库",
                format!(
                    "{} · 创建首个集合后，数据库会显示在目录中。",
                    connection.profile.name
                ),
            )
        } else {
            (
                "新建集合",
                format!("{} · {}", connection.profile.name, target.table.database),
            )
        };
        object_form(
            label,
            detail,
            fields,
            false,
            move |this, mut values, _, window, cx| {
                let name = values.pop().unwrap();
                let database = values
                    .pop()
                    .unwrap_or_else(|| target.table.database.clone());
                mongo::database_name(&database)?;
                mongo::collection_name(&name)?;
                let table = mongo_target(&database, &name);
                let operation = if new_database {
                    Operation::CreateDatabase(table)
                } else {
                    Operation::Create(table)
                };
                this.run_mongo_operation(target.clone(), operation, label, window, cx)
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

    fn run_mongo_operation(
        &mut self,
        target: TableTarget,
        operation: Operation,
        label: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let connection = target
            .connection(self)
            .context("连接已关闭或已重新打开，请重新选择目标")?;
        anyhow::ensure!(
            target.can_change(connection),
            "请等待操作完成，并先提交或撤销暂存改动"
        );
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
                        .any(|editor| editor.table.database == *database),
                "请等待操作完成、处理暂存改动并关闭数据库中的对象编辑器"
            ),
            Operation::CreateIndex { table, .. }
            | Operation::DropIndex { table, .. }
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
        for table in &mut browse.tables {
            if table.object == target.table
                || matches!(&operation, Operation::DropDatabase(database) if *database == table.object.database)
            {
                table.busy = true;
            }
        }
        self.status = format!("正在{label}…");
        self.status_error = false;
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
                    Ok(BrowseReply::MongoTransferred(count)) => this.status = format!("{label}完成 · {count} 个文档"),
                    other => {
                        let error = other.err().unwrap_or_else(|| anyhow::anyhow!("MongoDB 返回了不匹配的结果"));
                        this.status = if matches!(operation, Operation::Import { .. }) {
                            format!("{label} · {error}")
                        } else {
                            format!("{label} · {error:#}")
                        };
                        this.status_error = true;
                        if let Some(table) = browse.tables.iter_mut().find(|table| table.object == target.table) {
                            table.error = Some(this.status.clone());
                        }
                        cx.notify();
                        return;
                    }
                }
                this.status_error = false;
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
                    Operation::CreateIndex { table, .. } | Operation::DropIndex { table, .. } => {
                        this.load_database_table(target.connection, table, TableMode::Structure, 0, window, cx);
                    }
                    Operation::Import { table, .. } => {
                        this.load_database_table(target.connection, table, TableMode::Data, 0, window, cx);
                    }
                    Operation::Export { .. }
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

    pub(super) fn choose_mongo_format(
        &mut self,
        target: TableTarget,
        import: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !target.connection(self).is_some_and(|c| {
            target.can_change(c) && (!import || c.mongo_collection_can_change(&target.table))
        }) {
            return;
        }
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .centered()
                .title(if import {
                    "导入集合数据"
                } else {
                    "导出集合数据"
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(target.table.label())
                        .child(if import {
                            "JSON 可使用数组或逐行文档。CSV 首行须为字段名。"
                        } else {
                            "导出整个集合的数据。"
                        }),
                )
                .footer(
                    div().flex().justify_end().gap_2().children(
                        [
                            (Format::Json, "mongo-transfer-json", "JSON"),
                            (Format::Csv, "mongo-transfer-csv", "CSV"),
                        ]
                        .map(|(format, id, label)| {
                            let view = view.clone();
                            let target = target.clone();
                            Button::new(id).label(label).on_click(move |_, window, cx| {
                                window.close_dialog(cx);
                                let _ = view.update(cx, |this, cx| {
                                    this.prompt_mongo_file(
                                        target.clone(),
                                        import,
                                        format,
                                        window,
                                        cx,
                                    );
                                });
                            })
                        }),
                    ),
                )
        });
    }

    fn prompt_mongo_file(
        &mut self,
        target: TableTarget,
        import: bool,
        format: Format,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = match (import, format) {
            (true, Format::Json) => "导入 JSON",
            (false, Format::Json) => "导出 JSON",
            (true, Format::Csv) => "导入 CSV",
            (false, Format::Csv) => "导出 CSV",
        };
        let safe_name: String = target
            .table
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let prompt = if import {
            dialogs::open_file(
                match format {
                    Format::Json => "选择 MongoDB JSON 文件",
                    Format::Csv => "选择 MongoDB CSV 文件",
                },
                cx,
            )
        } else {
            dialogs::save_file(&format!("{safe_name}.{}", format.extension()), cx)
        };
        cx.spawn_in(window, async move |view, cx| {
            let path = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = match path {
                    Ok(None) => return,
                    Ok(Some(path)) if import => {
                        let detail = format!(
                            "{}\n追加文件中的文档。遇到重复键或服务端错误时，已写入的文档会保留。",
                            target.table.label()
                        );
                        let operation = Operation::Import {
                            table: target.table.clone(),
                            path,
                            format,
                        };
                        this.confirm_mongo_operation(target, operation, label, detail, window, cx);
                        return;
                    }
                    Ok(Some(path)) => {
                        let operation = Operation::Export {
                            table: target.table.clone(),
                            path,
                            format,
                        };
                        this.run_mongo_operation(target, operation, label, window, cx)
                    }
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    this.status = format!("{label} · {error:#}");
                    this.status_error = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn mongo_index_toolbar(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !connection.mongo_collection_can_change(&table.object) {
            return div().into_any_element();
        }
        let target = TableTarget::new(connection, &table.object);
        let drop_target = target.clone();
        let grid = table.grid.read(cx);
        let data = &grid.delegate().data;
        let selected = grid.selected_cell().and_then(|(row, _)| {
            let column = data.columns.iter().position(|name| name == "name")?;
            let Cell::Text(name) = data.rows.get(row)?.get(column)? else {
                return None;
            };
            (!matches!(name.as_str(), "_id_" | "*")).then(|| name.clone())
        });
        let disabled = !target.can_change(connection) || table.structure.is_none();
        div()
            .flex()
            .gap_2()
            .px_3()
            .pb_2()
            .child(
                Button::new("mongo-create-index")
                    .label("新建索引…")
                    .small()
                    .disabled(disabled)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let target = target.clone();
                        object_form(
                            "新建索引",
                            target.table.label(),
                            vec![
                                ("mongo-index-name", "索引名", String::new()),
                                (
                                    "mongo-index-keys",
                                    "索引键（JSON，例如 {\"field\": 1}）",
                                    String::new(),
                                ),
                            ],
                            true,
                            move |this, values, unique, window, cx| {
                                let [name, keys] = values.try_into().unwrap();
                                anyhow::ensure!(
                                    !name.trim().is_empty() && !name.contains('\0') && name != "*",
                                    "请输入有效的索引名"
                                );
                                anyhow::ensure!(
                                    !mongo::document(&keys)?.is_empty(),
                                    "请至少指定一个索引键"
                                );
                                let operation = Operation::CreateIndex {
                                    table: target.table.clone(),
                                    name,
                                    keys,
                                    unique,
                                };
                                this.run_mongo_operation(
                                    target.clone(),
                                    operation,
                                    "新建索引",
                                    window,
                                    cx,
                                )
                            },
                            window,
                            cx,
                        );
                    })),
            )
            .child(
                Button::new("mongo-drop-index")
                    .label("删除所选索引…")
                    .small()
                    .disabled(disabled || selected.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(name) = &selected {
                            let detail = format!(
                                "{} · {name}\n将永久删除此索引。",
                                drop_target.table.label()
                            );
                            let operation = Operation::DropIndex {
                                table: drop_target.table.clone(),
                                name: name.clone(),
                            };
                            this.confirm_mongo_operation(
                                drop_target.clone(),
                                operation,
                                "删除索引",
                                detail,
                                window,
                                cx,
                            );
                        }
                    })),
            )
            .into_any_element()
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
                    .label("查看文档…")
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
                            dialog.centered().title("查看文档").child(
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
        let target = TableTarget::new(connection, &table.object);
        let reset = target.clone();
        let find = table.mongo_find.clone().unwrap_or_default();
        let modified = !find.filter.trim().is_empty() || !find.sort.trim().is_empty();
        let disabled = !target.can_change(connection);
        let grid = table.grid.read(cx);
        let selected_field = ResultGrid::selected_cell(grid).and_then(|(row, column)| {
            let field = grid.delegate().data.columns.get(column)?;
            (table.mongo_fields && !field.starts_with('$') && !field.contains('.')).then_some(())?;
            let document = table.draft.as_ref()?.mongo_document(row)?;
            let document: Map<String, Value> = serde_json::from_str(document).ok()?;
            Some((
                field.clone(),
                field_filter(field, document.get(field)).to_string(),
            ))
        });
        let quick_target = target.clone();
        let quick_find = find.clone();
        let field_disabled = disabled || selected_field.is_none();
        div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .px_3()
            .py_1()
            .child(
                Button::new("mongo-find")
                    .label("筛选和排序…")
                    .small()
                    .disabled(disabled)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        let target = target.clone();
                        object_form(
                            "应用筛选和排序",
                            target.table.label(),
                            vec![
                                (
                                    "mongo-find-filter",
                                    "筛选条件（Extended JSON）",
                                    find.filter.clone(),
                                ),
                                (
                                    "mongo-find-sort",
                                    "排序（JSON，例如 {\"field\": -1}）",
                                    find.sort.clone(),
                                ),
                            ],
                            false,
                            move |this, values, _, window, cx| {
                                let [filter, sort] = values.try_into().unwrap();
                                let find = Find { filter, sort };
                                find.documents()?;
                                this.apply_mongo_find(&target, find, window, cx);
                                Ok(())
                            },
                            window,
                            cx,
                        );
                    })),
            )
            .when(modified, |bar| {
                bar.child(
                    Button::new("mongo-find-reset")
                        .label("清除筛选和排序")
                        .small()
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_mongo_find(&reset, Find::default(), window, cx);
                        })),
                )
            })
            .when(table.mongo_fields, |bar| {
                bar.children(
                    [
                        (0, "mongo-filter-value", "筛选所选值"),
                        (1, "mongo-sort-asc", "所选字段升序"),
                        (-1, "mongo-sort-desc", "所选字段降序"),
                    ]
                    .into_iter()
                    .map(|(direction, id, label)| {
                        let target = quick_target.clone();
                        let selected = selected_field.clone();
                        let original = quick_find.clone();
                        Button::new(id)
                            .label(label)
                            .small()
                            .disabled(field_disabled)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some((field, filter)) = &selected {
                                    let mut find = original.clone();
                                    if direction == 0 {
                                        find.filter = filter.clone();
                                    } else {
                                        find.sort = json!({ (field): direction }).to_string();
                                    }
                                    this.apply_mongo_find(&target, find, window, cx);
                                }
                            }))
                    }),
                )
            })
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
