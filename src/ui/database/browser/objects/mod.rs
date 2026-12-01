mod actions;
mod editor;
mod form;
pub(super) use actions::CatalogClass;
pub(super) use editor::CatalogEditor;
pub(super) use form::object_form;

use super::*;
use gpui_kit::component::label::Label;

pub(super) fn object_icon(kind: DriverKind) -> assets::IconName {
    match kind {
        DriverKind::Mysql | DriverKind::Postgres | DriverKind::Sqlite => assets::IconName::Table,
        DriverKind::Mongodb => assets::IconName::Files,
        DriverKind::Redis => assets::IconName::KeyRound,
        DriverKind::Elasticsearch => assets::IconName::Layers,
    }
}

impl ConnectionBrowser {
    fn listed_nodes(&self, queries: &BTreeMap<usize, SqlDraft>) -> &[Node] {
        let Some(selected) = &self.selected else {
            return &[];
        };
        let parent = match selected {
            Object::Table(table) => match &table.schema {
                Some(schema) => Object::pg_tables(&table.database, schema),
                None => {
                    let views = Object::Folder {
                        database: table.database.clone(),
                        section: Section::Views,
                    };
                    let keys = Object::Folder {
                        database: table.database.clone(),
                        section: Section::Keys,
                    };
                    if Node::find(&self.nodes, &keys).is_some() {
                        keys
                    } else if Node::find(&self.nodes, &views)
                        .is_some_and(|folder| Node::find(&folder.children, selected).is_some())
                    {
                        views
                    } else {
                        Object::Database(table.database.clone())
                    }
                }
            },
            Object::Query {
                database, index, ..
            } => {
                if let Some(schema) = queries.get(index).and_then(|draft| draft.schema.clone()) {
                    Object::PgFolder {
                        database: database.clone(),
                        schema,
                        section: Section::Queries,
                    }
                } else {
                    Object::Folder {
                        database: database.clone(),
                        section: Section::Queries,
                    }
                }
            }
            Object::PgRelation { table, section } => Object::PgFolder {
                database: table.database.clone(),
                schema: table.schema.clone().unwrap_or_default(),
                section: section.clone(),
            },
            Object::PgFunction {
                database, schema, ..
            } => Object::PgFolder {
                database: database.clone(),
                schema: schema.clone(),
                section: Section::Functions,
            },
            Object::CatalogItem {
                database, section, ..
            } => Object::Folder {
                database: database.clone(),
                section: section.clone(),
            },
            other => other.clone(),
        };
        let Some(node) = Node::find(&self.nodes, &parent) else {
            return &[];
        };
        match node.children.as_slice() {
            [folder, ..]
                if matches!(node.object, Object::Schema { .. })
                    && matches!(
                        folder.object,
                        Object::PgFolder {
                            section: Section::Tables,
                            ..
                        }
                    ) =>
            {
                &folder.children
            }
            [folder, ..]
                if matches!(node.object, Object::Database(_))
                    && matches!(
                        folder.object,
                        Object::Folder {
                            section: Section::Tables | Section::Collections | Section::Keys,
                            ..
                        }
                    ) =>
            {
                &folder.children
            }
            children => children,
        }
    }
}

fn column_width(label: &str) -> f32 {
    match label {
        "名称" | "注释" => 230.,
        "修改日期" => 160.,
        "行" | "文档数" => 76.,
        _ => 110.,
    }
}

impl Workbench {
    pub(in crate::ui) fn database_objects_center(&self, cx: &mut Context<Self>) -> AnyElement {
        let palette = Palette::new(self.workspace.dark);
        let connection = self.database.index().map(|i| &self.database.connections[i]);
        let online = connection.filter(|c| c.main.connected);
        let kind = connection.map(|c| c.profile.config.kind());
        let schemas = online.is_some_and(|c| {
            kind == Some(DriverKind::Postgres)
                && matches!(c.browse.selected, Some(Object::Database(_)))
        });
        let section = online.and_then(|c| match c.browse.selected.as_ref()? {
            Object::Folder { section, .. }
            | Object::PgFolder { section, .. }
            | Object::PgRelation { section, .. }
            | Object::CatalogItem { section, .. } => Some(section),
            Object::PgFunction { .. } => Some(&Section::Functions),
            Object::Query { .. } => Some(&Section::Queries),
            Object::Table(table) if c.mongo_is_view(table) => Some(&Section::Views),
            _ => None,
        });
        let names_only = matches!(
            section,
            Some(
                Section::Views
                    | Section::MaterializedViews
                    | Section::Functions
                    | Section::Queries
                    | Section::Indexes
                    | Section::Triggers
            )
        );
        let folder_status = online.and_then(|c| {
            let folder @ (Object::Folder { .. } | Object::PgFolder { .. } | Object::Schema { .. }) =
                c.browse.selected.as_ref()?
            else {
                return None;
            };
            let node = Node::find(&c.browse.nodes, folder)?;
            if node.loading {
                Some(("正在加载目录…".to_owned(), palette.muted))
            } else {
                node.error
                    .clone()
                    .map(|error| (error, rgb(0xd06470).into()))
            }
        });
        let columns = if kind == Some(DriverKind::Mysql) && section == Some(&Section::Functions) {
            &["名称", "修改日期", "类型", "具有确定性", "注释"][..]
        } else if kind == Some(DriverKind::Mysql) && section == Some(&Section::Views) {
            &["名称", "可更新"][..]
        } else if kind == Some(DriverKind::Postgres)
            && matches!(section, Some(Section::Views | Section::MaterializedViews))
        {
            &["名称", "所有者", "注释"][..]
        } else if kind == Some(DriverKind::Postgres) && section == Some(&Section::Functions) {
            &[
                "名称",
                "类型",
                "估算成本",
                "估计行数",
                "参数",
                "返回类型",
                "语言",
            ][..]
        } else if kind == Some(DriverKind::Mongodb) && section == Some(&Section::Views) {
            &["名称", "集合/视图"][..]
        } else if section == Some(&Section::Queries) {
            &["名称", "修改日期", "文件大小"][..]
        } else if names_only {
            &["名称"][..]
        } else if schemas {
            &["名称", "类型"][..]
        } else {
            kind.map_or(&["名称", "类型"][..], DriverKind::object_columns)
        };
        let width = columns.iter().map(|c| column_width(c)).sum::<f32>();
        let header = div()
            .flex()
            .flex_none()
            .border_b_1()
            .border_color(palette.border)
            .children(columns.iter().map(|&label| {
                div()
                    .w(px(column_width(label)))
                    .flex_none()
                    .border_r_1()
                    .border_color(palette.border)
                    .px_2()
                    .py_1()
                    .text_size(ui_px(12.))
                    .child(Label::new(label))
            }));
        let count = online.map_or(0, |c| c.browse.listed_nodes(&c.saved_queries).len());
        let section = section.cloned();
        let list = uniform_list(
            "database-object-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(index) = this.database.index() else {
                    return Vec::new();
                };
                let connection = &this.database.connections[index];
                let nodes = connection.browse.listed_nodes(&connection.saved_queries);
                let palette = Palette::new(this.workspace.dark);
                range
                    .filter_map(|i| {
                        let node = nodes.get(i)?;
                        let object = node.object.clone();
                        let name_editor =
                            this.table_name_editor(connection, &object, TableSurface::List, cx);
                        let editing = name_editor.is_some();
                        let schema = matches!(object, Object::Schema { .. });
                        let selected = connection.browse.list_selection.as_ref() == Some(&object);
                        let icon = if let Some(section) = section.as_ref().filter(|_| names_only) {
                            section.icon()
                        } else if schema {
                            assets::IconName::FolderOpen
                        } else {
                            object_icon(connection.profile.config.kind())
                        };
                        Some(
                            div()
                                .id(("database-object-list-row", i))
                                .test_support()
                                .h(px(24.))
                                .flex()
                                .items_center()
                                .bg(if selected {
                                    palette.tint
                                } else {
                                    palette.panel
                                })
                                .cursor_pointer()
                                .child(
                                    div()
                                        .w(px(column_width("名称")))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .px_2()
                                        .child(
                                            Icon::new(icon)
                                                .size(px(14.))
                                                .text_color(palette.accent),
                                        )
                                        .child(name_editor.unwrap_or_else(|| {
                                            div()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .text_size(ui_px(12.))
                                                .child(node.object.name().to_owned())
                                                .into_any_element()
                                        })),
                                )
                                .children(columns[1..].iter().enumerate().map(|(i, label)| {
                                    let value = if schema {
                                        "模式"
                                    } else {
                                        let offset = usize::from(
                                            connection.profile.config.kind() == DriverKind::Mongodb
                                                && section.as_ref() == Some(&Section::Views),
                                        );
                                        node.details.get(i + offset).map_or("", String::as_str)
                                    };
                                    div()
                                        .w(px(column_width(label)))
                                        .flex_none()
                                        .px_2()
                                        .text_ellipsis()
                                        .text_size(ui_px(12.))
                                        .child(value.to_owned())
                                }))
                                .when(!editing, |row| {
                                    row.on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if let Some(index) = this.database.index() {
                                                this.database.objects_focus.focus(window, cx);
                                                this.database.connections[index]
                                                    .browse
                                                    .list_selection = Some(object.clone());
                                                if event.click_count() == 2 {
                                                    this.open_list_selection(
                                                        TableMode::Data,
                                                        window,
                                                        cx,
                                                    );
                                                }
                                                cx.notify();
                                            }
                                        },
                                    ))
                                })
                                .map(|row| match &node.object {
                                    _ if editing => row.into_any_element(),
                                    Object::Query { .. } => this.query_object_menu(
                                        row,
                                        connection,
                                        &node.object,
                                        false,
                                        cx,
                                    ),
                                    Object::Table(table) => TableTarget::new(connection, table)
                                        .with_menu(row, TableSurface::List, cx),
                                    Object::CatalogItem { .. }
                                        if connection.profile.config.kind()
                                            == DriverKind::Sqlite =>
                                    {
                                        this.sqlite_object_menu(row, connection, node, false, cx)
                                    }
                                    Object::CatalogItem {
                                        section: Section::Functions,
                                        ..
                                    } if connection.profile.config.kind()
                                        == DriverKind::Mongodb =>
                                    {
                                        this.mongo_function_menu(
                                            row,
                                            connection,
                                            &node.object,
                                            TableSurface::List,
                                            cx,
                                        )
                                    }
                                    Object::Schema { .. }
                                    | Object::CatalogItem { .. }
                                    | Object::PgFolder { .. }
                                    | Object::PgRelation { .. }
                                    | Object::PgFunction { .. } => {
                                        this.pg_object_menu(row, connection, node, false, cx)
                                    }
                                    _ => row.into_any_element(),
                                }),
                        )
                    })
                    .collect()
            }),
        )
        .size_full();
        let list_body = div()
            .id("database-table-list-body")
            .test_support()
            .flex_1()
            .min_h_0()
            .child(list);
        let selected_node = online
            .and_then(|c| Some((c, Node::find(&c.browse.nodes, c.browse.selected.as_ref()?)?)));
        let query_toolbar = selected_node.and_then(|(connection, node)| {
            let parent = match &node.object {
                Object::Query { index, .. } => query_parent(connection.saved_queries.get(index)?),
                object @ (Object::Folder {
                    section: Section::Queries,
                    ..
                }
                | Object::PgFolder {
                    section: Section::Queries,
                    ..
                }) => object.clone(),
                _ => return None,
            };
            Some(self.query_list_toolbar(connection, parent, cx))
        });
        let catalog_toolbar = selected_node
            .and_then(|(connection, node)| self.catalog_list_toolbar(connection, &node.object, cx));
        let mongo_toolbar = selected_node.and_then(|(connection, node)| {
            self.mongo_create_collection_toolbar(connection, &node.object, cx)
        });
        let list_body = match selected_node {
            Some((c, node))
                if matches!(
                    node.object,
                    Object::Folder {
                        section: Section::Queries,
                        ..
                    } | Object::PgFolder {
                        section: Section::Queries,
                        ..
                    }
                ) =>
            {
                self.query_object_menu(list_body, c, &node.object, false, cx)
            }
            Some((c, node))
                if c.profile.config.kind() == DriverKind::Sqlite
                    && matches!(node.object, Object::Database(_) | Object::Folder { .. }) =>
            {
                self.sqlite_object_menu(list_body, c, node, false, cx)
            }
            Some((c, node)) if matches!(node.object, Object::PgFolder { .. }) => {
                self.pg_object_menu(list_body, c, node, false, cx)
            }
            Some((c, node))
                if c.profile.config.kind() == DriverKind::Mysql
                    && matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Views | Section::Functions,
                            ..
                        }
                    ) =>
            {
                self.mysql_folder_menu(list_body, c, node, false, cx)
            }
            Some((c, node)) if let Some(folder) = c.table_design_folder(&node.object) => {
                self.new_table_menu(list_body, c, folder, cx)
            }
            Some((c, node)) if c.profile.config.kind() == DriverKind::Mongodb => {
                self.mongo_folder_menu(list_body, c, &node.object, cx)
            }
            _ => list_body.into_any_element(),
        };
        div()
            .id(("module-workspace", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.panel)
            .track_focus(&self.database.objects_focus)
            .key_context("DatabaseTableBrowser")
            .on_action(cx.listener(|this, _: &RenameDatabaseTable, window, cx| {
                if !this.query_shortcut(TableSurface::List, false, window, cx) {
                    this.rename_selected_table(TableSurface::List, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteDatabaseTable, window, cx| {
                if !this.query_shortcut(TableSurface::List, true, window, cx)
                    && !this.mysql_delete_shortcut(TableSurface::List, window, cx)
                {
                    this.delete_selected_table(TableSurface::List, window, cx);
                }
            }))
            .child(self.database_pages(cx))
            .children(query_toolbar)
            .children(catalog_toolbar)
            .children(mongo_toolbar)
            .when_some(folder_status, |body, (message, color)| {
                body.child(
                    div()
                        .px_2()
                        .py_1()
                        .text_size(ui_px(12.))
                        .text_color(color)
                        .child(message),
                )
            })
            .child(
                div()
                    .id("database-objects")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_x_scroll()
                    .child(
                        div()
                            .size_full()
                            .min_w(px(width))
                            .flex()
                            .flex_col()
                            .child(header)
                            .child(list_body),
                    ),
            )
            .when_some(
                connection.filter(|c| c.main.error || (!c.main.connected && c.main.busy)),
                |body, c| {
                    body.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(ui_px(12.))
                            .text_color(if c.main.error {
                                rgb(0xd06470).into()
                            } else {
                                palette.muted
                            })
                            .child(c.main.message.clone()),
                    )
                },
            )
            .into_any_element()
    }
    pub(super) fn open_list_selection(
        &mut self,
        mode: TableMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let Some(object) = connection
            .browse
            .list_selection
            .clone()
            .filter(|_| connection.main.connected)
        else {
            return;
        };
        let id = connection.profile.id.clone();
        match object {
            Object::Table(table) => self.open_database_table_mode(id, table, mode, window, cx),
            _ => self.toggle_database_object(id, object, true, window, cx),
        }
    }
}
