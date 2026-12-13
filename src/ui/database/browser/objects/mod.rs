mod actions;
mod editor;
mod form;
mod toolbar;
pub(super) use actions::CatalogClass;
pub(super) use editor::CatalogEditor;
pub(super) use form::object_form;

use super::*;
use gpui_kit::base::InteractiveElementExt;
use gpui_kit::component::label::Label;
use gpui_kit::component::resizable::{HandleEdge, resize_handle};
use gpui_kit::component::scroll::ScrollableElement;

pub(super) fn object_icon(kind: DriverKind) -> assets::IconName {
    match kind {
        DriverKind::Mysql
        | DriverKind::Postgres
        | DriverKind::Sqlite
        | DriverKind::Dameng
        | DriverKind::SqlServer
        | DriverKind::Oracle => assets::IconName::Table,
        DriverKind::Mongodb => assets::IconName::Files,
        DriverKind::Redis => assets::IconName::KeyRound,
        DriverKind::Elasticsearch => assets::IconName::Layers,
    }
}

impl ConnectionBrowser {
    pub(in crate::ui::database) fn filter_list_selection(&mut self, query: &str) {
        if self
            .list_selection
            .as_ref()
            .is_some_and(|object| !object.matches_object_search(query))
        {
            self.list_selection = None;
            self.index_panel = None;
            self.rename = None;
        }
    }

    pub(super) fn listed_nodes(&self) -> &[Node] {
        let Some(node) = self
            .selected
            .as_ref()
            .and_then(|selected| Node::find(&self.nodes, selected))
        else {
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

impl Object {
    fn matches_object_search(&self, query: &str) -> bool {
        query.is_empty() || self.name().to_lowercase().contains(query)
    }
}

impl DatabaseConnection {
    fn object_search_text(&self, cx: &App) -> String {
        self.object_search.read(cx).value().trim().to_lowercase()
    }

    pub(in crate::ui::database::browser) fn object_list_selection(
        &self,
        cx: &App,
    ) -> Option<&Object> {
        self.browse
            .list_selection
            .as_ref()
            .filter(|object| object.matches_object_search(&self.object_search_text(cx)))
    }
}

const MIN_OBJECT_COLUMN_WIDTH: u16 = 48;
const OBJECT_COLUMN_FONT_SIZE: f32 = 12.;
const OBJECT_COLUMN_PADDING: Rems = rems(0.5);
const OBJECT_NAME_ICON: Pixels = px(14.);
const OBJECT_NAME_GAP: Rems = rems(0.25);

fn default_column_width(label: &str) -> u16 {
    match label {
        "名称" | "注释" => 230,
        "修改日期" => 160,
        "行" | "文档数" => 76,
        _ => 110,
    }
}

struct ObjectColumnDrag {
    connection: String,
    label: &'static str,
}

impl Node {
    fn object_list_value(&self, column: usize, details_offset: usize) -> &str {
        match column {
            0 => self.object.name(),
            _ if matches!(self.object, Object::Schema { .. }) => "模式",
            _ => self
                .details
                .get(column - 1 + details_offset)
                .map_or("", String::as_str),
        }
    }
}

impl Workbench {
    fn resize_object_column(
        &mut self,
        event: &DragMoveEvent<ObjectColumnDrag>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(index), Some((x, width))) = (
            self.database.index(),
            self.database.object_column_resize_origin,
        ) else {
            return;
        };
        let drag = event.drag(cx);
        if self.database.connections[index].profile.id != drag.connection {
            return;
        }
        self.set_object_column_width(
            index,
            drag.label,
            width + event.event.position.x - x,
            window,
            cx,
        );
    }

    fn fit_object_column(
        &mut self,
        column: usize,
        label: &'static str,
        details_offset: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let rows = if connection.main.connected {
            connection.browse.listed_nodes()
        } else {
            &[]
        };
        let query = connection.object_search_text(cx);
        let font = font(WORKBENCH_FONT_FAMILY);
        let font_size = ui_px(OBJECT_COLUMN_FONT_SIZE);
        let measure = |text: &str| {
            text.lines()
                .map(|line| {
                    let run = TextRun {
                        len: line.len(),
                        font: font.clone(),
                        color: black(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    window
                        .text_system()
                        .shape_line(line.into(), font_size, &[run], None)
                        .width()
                })
                .fold(Pixels::ZERO, Pixels::max)
        };
        let rem_size = window.rem_size();
        let icon_space = if column == 0 {
            OBJECT_NAME_ICON + OBJECT_NAME_GAP.to_pixels(rem_size)
        } else {
            Pixels::ZERO
        };
        let content_width = rows
            .iter()
            .filter(|node| connection.visible_node(node))
            .filter(|node| node.object.matches_object_search(&query))
            .map(|node| measure(node.object_list_value(column, details_offset)) + icon_space)
            .fold(measure(label), Pixels::max);
        let width = content_width + OBJECT_COLUMN_PADDING.to_pixels(rem_size) * 2. + px(1.);
        self.set_object_column_width(index, label, px(width.as_f32().ceil()), window, cx);
    }

    fn set_object_column_width(
        &mut self,
        index: usize,
        label: &'static str,
        width: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let width = width
            .as_f32()
            .round()
            .clamp(f32::from(MIN_OBJECT_COLUMN_WIDTH), f32::from(u16::MAX))
            as u16;
        let widths = &mut self.database.connections[index].object_column_widths;
        if widths
            .get(label)
            .copied()
            .unwrap_or_else(|| default_column_width(label))
            != width
        {
            widths.insert(label.to_owned(), width);
            self.schedule_save(window, cx);
            cx.notify();
        }
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui) fn database_objects_center(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let palette = Palette::new(self.dark);
        let connection = self.database.index().map(|i| &self.database.connections[i]);
        let online = connection.filter(|c| c.main.connected);
        let kind = connection.map(|c| c.profile.config.kind());
        let selected = online.and_then(|c| Some((c, c.browse.selected.as_ref()?)));
        let selected_node =
            selected.and_then(|(c, object)| Some((c, Node::find(&c.browse.nodes, object)?)));
        let schemas = matches!(
            kind,
            Some(DriverKind::Postgres | DriverKind::SqlServer | DriverKind::Oracle)
        ) && selected_node
            .is_some_and(|(_, node)| node.loaded && matches!(node.object, Object::Database(_)));
        let section = selected.and_then(|(_, object)| match object {
            Object::Folder { section, .. } | Object::PgFolder { section, .. } => Some(section),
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
        let catalog_status = online.and_then(|c| {
            let scope = c.browse.selected.as_ref();
            let target = c.catalog_refresh_node(scope);
            let (loading, error) = target
                .map_or((c.browse.loading, c.browse.error.as_ref()), |node| {
                    (node.loading, node.error.as_ref())
                });
            if loading {
                Some(("正在加载目录…".to_owned(), palette.muted, None))
            } else {
                error.map(|error| {
                    let retry = target
                        .filter(|_| c.can_refresh_catalog(scope))
                        .map(|node| node.id);
                    (error.clone(), rgb(0xd06470).into(), retry)
                })
            }
        });
        let columns = if kind == Some(DriverKind::Mysql) && section == Some(&Section::Functions) {
            &["名称", "修改日期", "类型", "具有确定性", "注释"][..]
        } else if kind == Some(DriverKind::Mysql) && section == Some(&Section::Views) {
            &["名称", "可更新"][..]
        } else if matches!(kind, Some(DriverKind::Postgres | DriverKind::Dameng))
            && matches!(section, Some(Section::Views | Section::MaterializedViews))
        {
            &["名称", "所有者", "注释"][..]
        } else if matches!(kind, Some(DriverKind::Dameng | DriverKind::Oracle))
            && section == Some(&Section::Functions)
        {
            &["名称", "模式", "返回类型", "状态"][..]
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
        } else if (matches!(kind, Some(DriverKind::SqlServer | DriverKind::Oracle))
            && matches!(section, Some(Section::Views | Section::MaterializedViews)))
            || (kind == Some(DriverKind::SqlServer) && section == Some(&Section::Functions))
        {
            &["名称", "模式", "类型", "注释"][..]
        } else if names_only {
            &["名称"][..]
        } else if schemas {
            &["名称", "类型"][..]
        } else {
            kind.map_or(&["名称", "类型"][..], DriverKind::object_columns)
        };
        let details_offset =
            usize::from(kind == Some(DriverKind::Mongodb) && section == Some(&Section::Views));
        let widths: Vec<_> = columns
            .iter()
            .map(|&label| {
                let width = connection
                    .and_then(|c| c.object_column_widths.get(label).copied())
                    .unwrap_or_else(|| default_column_width(label));
                px(f32::from(width.max(MIN_OBJECT_COLUMN_WIDTH)))
            })
            .collect();
        let width = widths.iter().copied().sum::<Pixels>();
        let header = div()
            .flex()
            .flex_none()
            .border_b_1()
            .border_color(palette.border)
            .children(
                columns
                    .iter()
                    .zip(&widths)
                    .enumerate()
                    .map(|(i, (&label, &width))| {
                        div()
                            .id(("database-object-column", i))
                            .test_support()
                            .relative()
                            .w(width)
                            .flex_none()
                            .when(connection.is_none(), |cell| {
                                cell.border_r_1().border_color(palette.border)
                            })
                            .px(OBJECT_COLUMN_PADDING)
                            .py_1()
                            .text_size(ui_px(OBJECT_COLUMN_FONT_SIZE))
                            .child(Label::new(label).text_ellipsis())
                            .when_some(connection, |cell, connection| {
                                cell.child(
                                    resize_handle(
                                        ("database-object-column-resize", i),
                                        Axis::Horizontal,
                                    )
                                    .inside(HandleEdge::Trailing)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                            this.database.object_column_resize_origin =
                                                Some((event.position.x, width));
                                        }),
                                    )
                                    .on_double_click(cx.listener(move |this, _, window, cx| {
                                        this.fit_object_column(
                                            i,
                                            label,
                                            details_offset,
                                            window,
                                            cx,
                                        );
                                    }))
                                    .on_drag(
                                        ObjectColumnDrag {
                                            connection: connection.profile.id.clone(),
                                            label,
                                        },
                                        |_, _, _, cx| cx.new(|_| Empty),
                                    ),
                                )
                            })
                    }),
            );
        let rows = online.map_or(&[][..], |c| c.browse.listed_nodes());
        let query = online.map_or_else(String::new, |c| c.object_search_text(cx));
        let hide_system = schemas
            && online.is_some_and(|c| c.profile.config.system_objects_visibility() == Some(false));
        let matches: Option<Vec<usize>> = (!query.is_empty() || hide_system).then(|| {
            rows.iter()
                .enumerate()
                .filter_map(|(i, node)| {
                    ((!hide_system || !node.system) && node.object.matches_object_search(&query))
                        .then_some(i)
                })
                .collect()
        });
        let count = matches.as_ref().map_or(rows.len(), Vec::len);
        let no_matches = count == 0 && !query.is_empty() && !rows.is_empty();
        let section = section.cloned();
        let list = uniform_list(
            "database-object-list",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(index) = this.database.index() else {
                    return Vec::new();
                };
                let connection = &this.database.connections[index];
                let nodes = connection.browse.listed_nodes();
                let table_view = this.database_view();
                let palette = Palette::new(table_view.dark);
                range
                    .filter_map(|i| {
                        let node = nodes.get(matches.as_ref().map_or(i, |rows| rows[i]))?;
                        let object = node.object.clone();
                        let name_editor = table_view.table_name_editor(connection, &object, cx);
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
                                        .id(("database-object-cell", 0usize))
                                        .test_support()
                                        .w(widths[0])
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .gap(OBJECT_NAME_GAP)
                                        .px(OBJECT_COLUMN_PADDING)
                                        .child(
                                            Icon::new(icon)
                                                .size(OBJECT_NAME_ICON)
                                                .text_color(palette.accent),
                                        )
                                        .child(name_editor.unwrap_or_else(|| {
                                            div()
                                                .min_w_0()
                                                .text_ellipsis()
                                                .text_size(ui_px(OBJECT_COLUMN_FONT_SIZE))
                                                .child(
                                                    node.object_list_value(0, details_offset)
                                                        .to_owned(),
                                                )
                                                .into_any_element()
                                        })),
                                )
                                .children(widths[1..].iter().enumerate().map(|(i, &width)| {
                                    div()
                                        .id(("database-object-cell", i + 1))
                                        .test_support()
                                        .w(width)
                                        .flex_none()
                                        .px(OBJECT_COLUMN_PADDING)
                                        .text_ellipsis()
                                        .text_size(ui_px(OBJECT_COLUMN_FONT_SIZE))
                                        .child(
                                            node.object_list_value(i + 1, details_offset)
                                                .to_owned(),
                                        )
                                }))
                                .when(!editing, |row| {
                                    row.on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            if let Some(index) = this.database.index() {
                                                this.database.objects_focus.focus(window, cx);
                                                let browse =
                                                    &mut this.database.connections[index].browse;
                                                browse.rename = None;
                                                browse.list_selection = Some(object.clone());
                                                if event.click_count() == 2 {
                                                    this.database_actions().open_list_selection(
                                                        TableMode::Data,
                                                        window,
                                                        cx,
                                                    );
                                                } else if let Object::Table(table) = &object {
                                                    this.database_actions().select_index_details(
                                                        index, table, window, cx,
                                                    );
                                                }
                                                cx.notify();
                                            }
                                        },
                                    ))
                                })
                                .map(|row| match &node.object {
                                    _ if editing => row.into_any_element(),
                                    Object::Query { .. } => table_view.query_object_menu(
                                        row,
                                        connection,
                                        &node.object,
                                        false,
                                        cx,
                                    ),
                                    Object::Table(table) => {
                                        TableTarget::new(connection, table).with_menu(row, cx)
                                    }
                                    Object::CatalogItem { .. }
                                        if connection.profile.config.kind()
                                            == DriverKind::Sqlite =>
                                    {
                                        table_view
                                            .sqlite_object_menu(row, connection, node, false, cx)
                                    }
                                    Object::CatalogItem {
                                        section: Section::Functions,
                                        ..
                                    } if connection.profile.config.kind()
                                        == DriverKind::Mongodb =>
                                    {
                                        table_view.mongo_function_menu(
                                            row,
                                            connection,
                                            &node.object,
                                            cx,
                                        )
                                    }
                                    Object::Folder { .. }
                                        if connection.profile.config.kind()
                                            == DriverKind::Dameng =>
                                    {
                                        table_view.pg_object_menu(row, connection, node, false, cx)
                                    }
                                    Object::Schema { .. }
                                    | Object::CatalogItem { .. }
                                    | Object::PgFolder { .. }
                                    | Object::PgRelation { .. }
                                    | Object::PgFunction { .. } => {
                                        table_view.pg_object_menu(row, connection, node, false, cx)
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
            .when_else(
                no_matches,
                |body| {
                    body.child(
                        div()
                            .px_2()
                            .py_1()
                            .text_size(ui_px(12.))
                            .text_color(palette.muted)
                            .child(tr("没有匹配的对象")),
                    )
                },
                |body| body.child(list),
            );
        let query_toolbar = selected_node.and_then(|(connection, node)| {
            let parent = match &node.object {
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
        let table_toolbar = connection
            .and_then(|c| self.table_list_toolbar(c, selected.map(|(_, scope)| scope), cx));
        let view = cx.entity().downgrade();
        let list_body = match selected_node {
            None if selected.is_none()
                && let Some(c) = online.filter(|c| {
                    !matches!(
                        c.profile.config.kind(),
                        DriverKind::Dameng | DriverKind::SqlServer | DriverKind::Oracle
                    )
                }) =>
            {
                self.query_object_menu(list_body, c, &Object::connection_queries(), false, cx)
            }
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
            Some((c, node))
                if matches!(node.object, Object::PgFolder { .. })
                    || (c.profile.config.kind() == DriverKind::Dameng
                        && matches!(node.object, Object::Folder { .. })) =>
            {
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
            Some((c, node))
                if matches!(
                    node.object,
                    Object::Folder {
                        section: Section::Keys,
                        ..
                    }
                ) =>
            {
                self.redis_keys_folder_menu(list_body, c, &node.object, cx)
            }
            Some((c, node)) => {
                let id = c.profile.id.clone();
                let scope = node.object.clone();
                list_body
                    .context_menu(move |menu, _, cx| {
                        let Some(workbench) = view.upgrade() else {
                            return menu;
                        };
                        let database = &workbench.read(cx).database;
                        let Some(index) = database.connection_index(&id) else {
                            return menu;
                        };
                        menu.item(
                            database.connections[index]
                                .catalog_list_refresh_item(&view, Some(scope.clone())),
                        )
                    })
                    .into_any_element()
            }
            _ => list_body.into_any_element(),
        };
        let index_details = online.and_then(|c| self.index_details_panel(c, palette, cx));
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
                if !this.database_actions().query_shortcut(false, window, cx) {
                    this.database_actions().rename_selected_table(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteDatabaseTable, window, cx| {
                if !this.database_actions().query_shortcut(true, window, cx)
                    && !this.database_actions().mysql_delete_shortcut(window, cx)
                {
                    this.database_actions().delete_selected_table(window, cx);
                }
            }))
            .child(self.database_pages(cx))
            .when_some(connection, |body, connection| {
                body.child(
                    div()
                        .id("database-object-toolbar")
                        .test_support()
                        .flex_none()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .bg(palette.soft)
                        .border_b_1()
                        .border_color(palette.border)
                        .children(query_toolbar)
                        .children(catalog_toolbar)
                        .children(table_toolbar)
                        .child(
                            table_icon_button(
                                "database-object-refresh",
                                assets::IconName::RefreshCw,
                                "刷新",
                                connection.can_refresh_catalog(connection.browse.selected.as_ref()),
                            )
                            .tooltip(format!(
                                "{} ({})",
                                tr("刷新"),
                                shortcuts::label(self.shortcuts, Shortcut::Refresh)
                            ))
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.database_actions().refresh_current_catalog(window, cx);
                                },
                            )),
                        )
                        .child(
                            div().ml_auto().w(px(220.)).max_w_full().child(
                                Input::new(&connection.object_search)
                                    .id("database-object-search")
                                    .small()
                                    .text_size(ui_px(12.))
                                    .prefix(
                                        action_icon(assets::IconName::Search, true).size(px(13.)),
                                    )
                                    .cleanable(true),
                            ),
                        ),
                )
            })
            .when_some(catalog_status, |body, (message, color, retry)| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .text_size(ui_px(12.))
                        .text_color(color)
                        .child(message)
                        .when_some(retry, |status, node_id| {
                            status.child(
                                Button::new(SharedString::from(format!(
                                    "database-retry-{node_id}"
                                )))
                                .label(tr("重试"))
                                .small()
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        this.database_actions().refresh_current_catalog(window, cx)
                                    },
                                )),
                            )
                        }),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(index_details.is_some(), |area| {
                        area.on_drag_move(cx.listener(Workbench::resize_index_details))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .child(
                                div()
                                    .id("database-objects")
                                    .test_support()
                                    .size_full()
                                    .overflow_x_scroll()
                                    .track_scroll(&self.database.objects_scroll)
                                    .on_drag_move(cx.listener(Workbench::resize_object_column))
                                    .child(
                                        div()
                                            .size_full()
                                            .min_w(width)
                                            .flex()
                                            .flex_col()
                                            .child(header)
                                            .child(list_body),
                                    ),
                            )
                            .horizontal_scrollbar(&self.database.objects_scroll),
                    )
                    .children(index_details),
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
}

impl DatabaseActions<'_> {
    pub(super) fn open_list_selection(
        &mut self,
        mode: TableMode,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(index) = self.database.index() else {
            return;
        };
        let connection = &self.database.connections[index];
        let Some(object) = connection
            .object_list_selection(cx)
            .cloned()
            .filter(|_| connection.main.connected)
        else {
            return;
        };
        let id = connection.profile.id.clone();
        let kind = connection.profile.config.kind();
        match object {
            Object::Table(table) => self.open_database_table_mode(id, table, mode, window, cx),
            Object::Query { index: query, .. } => self.open_sql_query(index, query, window, cx),
            Object::PgRelation { table, .. } => self.open_database_table(id, table, window, cx),
            Object::PgFunction { .. } => self.catalog_definition(&id, object, false, window, cx),
            Object::CatalogItem {
                ref section,
                ref name,
                ..
            } if kind == DriverKind::Sqlite => {
                self.open_sqlite_item(&id, section, name, window, cx);
            }
            Object::CatalogItem { .. } if kind == DriverKind::Mongodb => {
                self.design_mongo_catalog(&id, object, window, cx);
            }
            Object::CatalogItem {
                database,
                section,
                procedure,
                name,
            } => {
                self.open_mysql_item(&id, &database, &section, procedure, &name, window, cx);
            }
            object => self.select_database_object(id, object, true, window, cx),
        }
    }
}
