use super::*;

impl DatabaseActions<'_> {
    pub(super) fn refresh_database_tree(
        &mut self,
        group: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let connections: Vec<_> = self
            .database
            .connections
            .iter()
            .enumerate()
            .filter(|(_, connection)| {
                group.is_none_or(|id| connection.profile.group.as_deref() == Some(id))
            })
            .map(|(index, _)| index)
            .collect();
        for index in connections {
            self.refresh_catalog(index, None, window, cx);
        }
        cx.notify();
    }
}

impl DatabaseView<'_> {
    fn database_node(
        &self,
        connection: &DatabaseConnection,
        node: &Node,
        depth: usize,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let palette = Palette::new(self.dark);
        let id = connection.profile.id.clone();
        let object = node.object.clone();
        let kind = connection.profile.config.kind();
        let redis_database = kind == DriverKind::Redis && matches!(object, Object::Database(_));
        let name = node.object.name();
        let label = if redis_database {
            node.redis_key_count.map_or_else(
                || format!("{name}，键数未知"),
                |count| format!("{name}，{count} 个键"),
            )
        } else {
            name.to_owned()
        };
        let (icon, color) = match &object {
            Object::Database(_) if kind == DriverKind::Dameng => {
                (assets::IconName::FolderOpen, palette.accent)
            }
            Object::Database(_) => (
                assets::IconName::Database,
                if node.loaded {
                    rgb(0x18a673).into()
                } else {
                    palette.muted
                },
            ),
            Object::Schema { .. } => (assets::IconName::FolderOpen, palette.accent),
            Object::Folder { section, .. } | Object::PgFolder { section, .. } => {
                (section.icon(), palette.accent)
            }
            _ => unreachable!("only navigation items are rendered in the database tree"),
        };
        let expandable = object.can_expand_in_tree();
        let has_arrow = expandable
            && node.loaded
            && node
                .children
                .iter()
                .any(|child| child.object.is_navigation_item() && connection.visible_node(child));
        let selected = self.database.selected_group.is_none()
            && self.database.active.as_ref() == Some(&id)
            && connection.browse.catalog.selected.as_ref() == Some(&object);
        let mut body = div().flex().flex_col().child(
            div()
                .id(node.element_id())
                .role(Role::TreeItem)
                .aria_label(label)
                .aria_selected(selected)
                .when(has_arrow, |row| row.aria_expanded(node.expanded))
                .test_support()
                .flex()
                .items_center()
                .gap_1()
                .min_h(TREE_ROW_HEIGHT)
                .pl(px(4. + depth as f32 * 14.))
                .pr_1()
                .when(node.can_open, |row| row.cursor_pointer())
                .rounded_md()
                .bg(if selected {
                    palette.tint
                } else {
                    palette.background
                })
                .child(
                    div()
                        .w(px(17.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(has_arrow, |slot| {
                            let id = id.clone();
                            let object = object.clone();
                            slot.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "database-disclosure-{}",
                                        node.id
                                    )))
                                    .test_support()
                                    .child(
                                        action_icon(
                                            if node.expanded {
                                                assets::IconName::ChevronDown
                                            } else {
                                                assets::IconName::ChevronRight
                                            },
                                            true,
                                        )
                                        .size(px(12.)),
                                    )
                                    .on_click(cx.listener(
                                        move |this, event: &ClickEvent, window, cx| {
                                            cx.stop_propagation();
                                            if event.click_count() == 1 {
                                                this.database.sidebar.tree_focus.focus(window, cx);
                                                this.database_actions().select_database_object(
                                                    id.clone(),
                                                    object.clone(),
                                                    true,
                                                    window,
                                                    cx,
                                                );
                                            }
                                        },
                                    )),
                            )
                        }),
                )
                .child(Icon::new(icon).size(px(15.)).text_color(color))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(12.))
                        .text_ellipsis()
                        .child(name.to_owned()),
                )
                .when(redis_database, |row| {
                    row.child(
                        div()
                            .id("redis-database-key-count")
                            .test_support()
                            .flex_none()
                            .text_size(ui_px(11.))
                            .text_color(palette.muted)
                            .child(
                                node.redis_key_count
                                    .map_or_else(|| "—".into(), |count| count.to_string()),
                            ),
                    )
                })
                .map(|row| {
                    if !node.can_open {
                        return row
                            .text_color(palette.muted)
                            .tooltip(|w, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tr("此数据库禁止连接"))
                                    .build(w, cx)
                            })
                            .into_any_element();
                    }
                    let row =
                        row.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.database.sidebar.tree_focus.focus(window, cx);
                            this.database_actions().select_database_object(
                                id.clone(),
                                object.clone(),
                                event.click_count() == 2,
                                window,
                                cx,
                            );
                        }));
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Queries,
                            ..
                        } | Object::PgFolder {
                            section: Section::Queries,
                            ..
                        }
                    ) {
                        return self.query_object_menu(row, connection, &node.object, true, cx);
                    }
                    if kind == DriverKind::Sqlite && matches!(node.object, Object::Folder { .. }) {
                        return self.sqlite_object_menu(row, connection, node, true, cx);
                    }
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Views | Section::Functions,
                            ..
                        }
                    ) && kind == DriverKind::Mysql
                    {
                        return self.mysql_folder_menu(row, connection, node, true, cx);
                    }
                    if matches!(node.object, Object::Schema { .. } | Object::PgFolder { .. })
                        || (kind == DriverKind::Dameng
                            && matches!(node.object, Object::Folder { .. }))
                    {
                        return self.pg_object_menu(row, connection, node, true, cx);
                    }
                    if matches!(
                        node.object,
                        Object::Folder {
                            section: Section::Keys,
                            ..
                        }
                    ) {
                        return self.redis_keys_folder_menu(row, connection, &node.object, cx);
                    }
                    if kind == DriverKind::Mongodb
                        && matches!(
                            node.object,
                            Object::Folder {
                                section: Section::Collections | Section::Views | Section::Functions,
                                ..
                            }
                        )
                    {
                        let id = connection.profile.id.clone();
                        let object = node.object.clone();
                        let row = row.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                this.database_actions().select_database_object(
                                    id.clone(),
                                    object.clone(),
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        );
                        return self.mongo_folder_menu(row, connection, &node.object, cx);
                    }
                    if let Some(folder) = connection.table_design_folder(&node.object)
                        && matches!(node.object, Object::Folder { .. } | Object::Schema { .. })
                    {
                        let id = connection.profile.id.clone();
                        let selected = folder.clone();
                        let row = row.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, window, cx| {
                                this.database_actions().select_database_object(
                                    id.clone(),
                                    selected.clone(),
                                    false,
                                    window,
                                    cx,
                                );
                            }),
                        );
                        return self.new_table_menu(row, connection, folder, cx);
                    }
                    if !matches!(node.object, Object::Database(_)) {
                        return row.into_any_element();
                    }
                    let view = cx.entity().downgrade();
                    let select_id = connection.profile.id.clone();
                    let object = node.object.clone();
                    let connection_id = select_id.clone();
                    let menu_id = select_id.clone();
                    let node_id = node.id;
                    let open = !node.loaded;
                    let loading = node.loading;
                    let database = node.object.name().to_owned();
                    row.on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, window, cx| {
                            this.database_actions().select_database_object(
                                select_id.clone(),
                                object.clone(),
                                false,
                                window,
                                cx,
                            );
                        }),
                    )
                    .context_menu(move |menu, window, cx| {
                        let (label, icon) = if kind == DriverKind::Dameng && open {
                            ("打开模式", assets::IconName::FolderOpen)
                        } else if kind == DriverKind::Dameng {
                            ("关闭模式", assets::IconName::FolderClosed)
                        } else if open {
                            ("打开数据库", assets::IconName::FolderOpen)
                        } else {
                            ("关闭数据库", assets::IconName::FolderClosed)
                        };
                        let connection_id = connection_id.clone();
                        let menu = menu.item(
                            tree_menu_item(&view, label, icon, move |this, window, cx| {
                                this.database_actions().set_database_open(
                                    &connection_id,
                                    node_id,
                                    open,
                                    window,
                                    cx,
                                );
                            })
                            .disabled(loading),
                        );
                        if let Some(workbench) = view.upgrade()
                            && let Some(index) =
                                workbench.read(cx).database.connection_index(&menu_id)
                        {
                            let connection = &workbench.read(cx).database.connections[index];
                            let target = TableTarget::new(
                                connection,
                                &TableRef {
                                    database: database.clone(),
                                    schema: None,
                                    name: String::new(),
                                },
                            );
                            let ready = connection.catalog_scope_ready(Some(&database))
                                && connection.can_manage(cx);
                            let writable = target.can_change(connection);
                            let menu = menu.item(connection.console_item(&view, Some(&database)));
                            let menu = if kind.is_sql() {
                                menu.item(connection.data_transfer_item(&view, Some(&target.table)))
                            } else {
                                menu
                            };
                            let menu = if matches!(kind, DriverKind::Mongodb | DriverKind::Redis) {
                                menu.item(connection.sql_script_item(&view, Some(&database)))
                            } else {
                                menu
                            };
                            let menu = match kind {
                                DriverKind::Sqlite => {
                                    connection.sqlite_database_menu(&view, menu, Some(&database))
                                }
                                DriverKind::Mysql => {
                                    connection.mysql_menu(&view, menu, Some(&database), cx)
                                }
                                DriverKind::Mongodb => {
                                    connection.mongo_database_menu(&view, &database, menu)
                                }
                                DriverKind::Redis => {
                                    connection.redis_database_menu(&view, &database, menu, loading)
                                }
                                DriverKind::Postgres => {
                                    connection.pg_database_menu(&view, menu, &database, cx)
                                }
                                DriverKind::Dameng => connection
                                    .pg_catalog_menu(&view, menu, None, Some(&database), cx)
                                    .item(connection.sql_script_item(&view, Some(&database)))
                                    .item(connection.new_query_item(&view, &database))
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::Oracle => menu
                                    .item(connection.sql_script_item(&view, Some(&database)))
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::SqlServer => menu
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                                DriverKind::Elasticsearch => menu
                                    .separator()
                                    .item(connection.catalog_refresh_item(&view, Some(&database))),
                            };
                            let menu = if matches!(kind, DriverKind::Mysql | DriverKind::Sqlite) {
                                target.dump_menu(
                                    &view,
                                    menu,
                                    ready,
                                    kind == DriverKind::Mysql,
                                    window,
                                    cx,
                                )
                            } else {
                                menu
                            };
                            return if matches!(
                                kind,
                                DriverKind::Postgres | DriverKind::Sqlite | DriverKind::Dameng
                            ) {
                                target.maintenance_menu(
                                    &view, kind, menu, ready, writable, window, cx,
                                )
                            } else {
                                menu
                            };
                        }
                        menu
                    })
                    .into_any_element()
                }),
        );
        if expandable && node.expanded {
            if node.loading {
                body = body.child(
                    div()
                        .pl(px(26. + depth as f32 * 14.))
                        .py_1()
                        .text_size(ui_px(11.))
                        .text_color(palette.muted)
                        .child(tr("正在加载…")),
                );
            }
            if let Some(error) = &node.error {
                let id = connection.profile.id.clone();
                let object = node.object.clone();
                body = body.child(
                    div()
                        .pl(px(20. + depth as f32 * 14.))
                        .text_size(ui_px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone())
                        .child(
                            Button::new(SharedString::from(format!("database-retry-{}", node.id)))
                                .label(tr("重试"))
                                .small()
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.database_actions().load_database_catalog(
                                        id.clone(),
                                        Some(object.clone()),
                                        window,
                                        cx,
                                    )
                                })),
                        ),
                );
            }
        }
        body.into_any_element()
    }
    pub(super) fn database_connection_row(
        &self,
        index: usize,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let palette = Palette::new(self.dark);
        let connection = &self.database.connections[index];
        let id = connection.profile.id.clone();
        let toggle_id = id.clone();
        let select_id = id.clone();
        let menu_id = id.clone();
        let delete_id = id.clone();
        let selected = self.database.selected_group.is_none()
            && self.database.active.as_ref() == Some(&id)
            && connection.browse.catalog.selected.is_none();
        let view = cx.entity().downgrade();
        let payload = ConnectionDrag {
            id: id.clone(),
            name: connection.profile.name.clone(),
        };
        let mut body = div().flex().flex_col().child(
            div()
                .id(("database-connection", index))
                .test_support()
                .when(selected, |row| {
                    row.track_focus(&self.database.sidebar.connection_focus)
                        .key_context("DatabaseConnection")
                        .on_action(cx.listener(
                            move |this, _: &DeleteDatabaseConnection, window, cx| {
                                this.database_actions()
                                    .confirm_remove_database(&delete_id, window, cx);
                            },
                        ))
                })
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .min_h(TREE_ROW_HEIGHT)
                .rounded_md()
                .cursor_pointer()
                .bg(if selected {
                    palette.tint
                } else {
                    palette.background
                })
                .when(connection.main.connected, |row| {
                    row.child(
                        Button::new(("database-expand-connection", index))
                            .ghost()
                            .with_size(TREE_ROW_HEIGHT)
                            .icon(
                                action_icon(
                                    if connection.browse.catalog.expanded {
                                        assets::IconName::ChevronDown
                                    } else {
                                        assets::IconName::ChevronRight
                                    },
                                    true,
                                )
                                .size(px(12.)),
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.toggle_database_connection(toggle_id.clone(), window, cx);
                            })),
                    )
                })
                .when(!connection.main.connected, |row| {
                    row.child(div().w(px(20.)).flex_none())
                })
                .child(
                    database_product_icon(connection.profile.config.connection_type(), 16.)
                        .grayscale(!connection.main.connected),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(ui_px(12.))
                        .text_ellipsis()
                        .child(connection.profile.name.clone()),
                )
                .on_drag(payload, |payload, _, _, cx| cx.new(|_| payload.clone()))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, _, window, cx| {
                        this.database.select_connection(&select_id);
                        this.database.sidebar.connection_focus.focus(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }),
                )
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        this.toggle_database_connection(id.clone(), window, cx);
                    } else {
                        this.database.select_connection(&id);
                        this.database.sidebar.connection_focus.focus(window, cx);
                        this.persist(cx);
                        cx.notify();
                    }
                }))
                .context_menu(move |menu, window, cx| {
                    let Some(workbench) = view.upgrade() else {
                        return menu;
                    };
                    let db = &workbench.read(cx).database;
                    let Some(index) = db.connection_index(&menu_id) else {
                        return menu;
                    };
                    let c = &db.connections[index];
                    let menu = menu.action_context(db.sidebar.connection_focus.clone());
                    let menu =
                        connection_menu(&view, c, menu, cx).item(c.console_item(&view, None));
                    let group = c.profile.group.clone();
                    let choices: Vec<_> = db
                        .groups
                        .iter()
                        .map(|g| (g.id.clone(), g.name.clone()))
                        .collect();
                    let id = menu_id.clone();
                    let group_view = view.clone();
                    let mysql = c.profile.config.kind() == DriverKind::Mysql;
                    let reload = TableTarget::new(
                        c,
                        &TableRef {
                            database: String::new(),
                            schema: None,
                            name: String::new(),
                        },
                    );
                    let ready = c.catalog_scope_ready(None) && c.can_manage(cx);
                    let menu = if mysql {
                        reload.maintenance_menu(
                            &view,
                            DriverKind::Mysql,
                            menu,
                            ready,
                            true,
                            window,
                            cx,
                        )
                    } else {
                        menu
                    };
                    menu.submenu("管理组", window, cx, move |m, w, cx| {
                        let create = id.clone();
                        let remove = id.clone();
                        let move_id = id.clone();
                        let view = group_view.clone();
                        let groups = choices.clone();
                        let current = group.clone();
                        let m = m.item(tree_menu_item(
                            &group_view,
                            "新建组",
                            assets::IconName::FolderPlus,
                            move |wb, w, cx| {
                                wb.database_actions().open_database_group(None, w, cx);
                                if let Some(editor) = &mut wb.database.group_editor {
                                    editor.member = Some(create.clone())
                                }
                            },
                        ));
                        let m = if groups.is_empty() {
                            m.item(PopupMenuItem::new("移动到").disabled(true))
                        } else {
                            m.submenu("移动到", w, cx, move |mut m, _, _| {
                                for (choice, name) in &groups {
                                    let connection = move_id.clone();
                                    let dest = choice.clone();
                                    m = m.item(
                                        tree_menu_item(
                                            &view,
                                            name,
                                            assets::IconName::FolderOpen,
                                            move |wb, _, cx| {
                                                wb.move_database_connection(
                                                    &connection,
                                                    Some(dest.clone()),
                                                    cx,
                                                )
                                            },
                                        )
                                        .disabled(current.as_ref() == Some(choice)),
                                    );
                                }
                                m
                            })
                        };
                        m.item(
                            tree_menu_item(
                                &group_view,
                                "从组中排除",
                                assets::IconName::FolderOpen,
                                move |wb, _, cx| wb.move_database_connection(&remove, None, cx),
                            )
                            .disabled(group.is_none()),
                        )
                    })
                }),
        );
        if connection.browse.catalog.expanded && connection.main.connected {
            if connection.browse.catalog.loading {
                body = body.child(
                    div()
                        .pl_5()
                        .text_size(ui_px(11.))
                        .text_color(palette.muted)
                        .child(tr("正在加载数据库…")),
                );
            }
            if let Some(error) = &connection.browse.catalog.error {
                body = body.child(
                    div()
                        .pl_4()
                        .text_size(ui_px(11.))
                        .text_color(rgb(0xe58b98))
                        .child(error.clone()),
                );
            }
            let kind = connection.profile.config.kind();
            let catalog = &connection.browse.catalog;
            let connection_queries = Object::connection_queries();
            let queries = catalog.find(&connection_queries).filter(|node| {
                kind != DriverKind::Dameng
                    && (kind == DriverKind::Elasticsearch
                        || !node.children.is_empty()
                        || catalog.selected.as_ref() == Some(&connection_queries))
            });
            let catalogs = catalog.nodes.iter().rev().filter(|node| {
                node.object.is_navigation_item()
                    && connection.visible_node(node)
                    && node.object != connection_queries
                    && (kind != DriverKind::Mongodb
                        || catalog.mongo_show_system
                        || !mongodb::system_database(node.object.name()))
            });
            let mut visible: Vec<_> = queries
                .into_iter()
                .chain(catalogs)
                .map(|node| (node, 1))
                .collect();
            while let Some((node, depth)) = visible.pop() {
                body = body.child(self.database_node(connection, node, depth, cx));
                if node.object.can_expand_in_tree() && node.expanded {
                    visible.extend(
                        node.children
                            .iter()
                            .rev()
                            .filter(|child| {
                                child.object.is_navigation_item() && connection.visible_node(child)
                            })
                            .map(|child| (child, depth + 1)),
                    );
                }
            }
        }
        body.into_any_element()
    }
}

impl Workbench {
    fn collapse_database_tree(&mut self, cx: &mut Context<Self>) {
        let searching = !self
            .database
            .sidebar
            .search
            .read(cx)
            .value()
            .trim()
            .is_empty();
        for group in &mut self.database.groups {
            group.collapsed = true;
            if searching {
                self.database
                    .sidebar
                    .search_collapsed_groups
                    .insert(group.id.clone());
            }
        }
        for connection in &mut self.database.connections {
            connection.browse.catalog.expanded = false;
            for node in &mut connection.browse.catalog.nodes {
                node.collapse();
            }
        }
        self.persist(cx);
        cx.notify();
    }
}

impl DatabaseView<'_> {
    pub(in crate::ui::database) fn database_tree(&self, cx: &mut Context<Workbench>) -> AnyElement {
        let palette = Palette::new(self.dark);
        let view = cx.entity().downgrade();
        let query = self
            .database
            .sidebar
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let mut rows: Vec<_> = (0..self.database.groups.len())
            .filter_map(|index| self.database_group_row(index, &query, cx))
            .collect();
        rows.extend(
            self.database
                .group_editor
                .as_ref()
                .filter(|e| e.id.is_none())
                .map(|editor| Self::database_group_input(editor, false)),
        );
        rows.extend(
            self.database
                .connections
                .iter()
                .enumerate()
                .filter(|(_, connection)| {
                    connection.profile.group.is_none() && connection.matches_search(&query)
                })
                .map(|(index, _)| self.database_connection_row(index, cx)),
        );
        let no_matches = !query.is_empty() && rows.is_empty();
        let (pin_icon, pin_label) = if self.database.sidebar.auto_hide {
            (assets::IconName::PinOff, "固定左侧菜单")
        } else {
            (assets::IconName::Pin, "取消固定左侧菜单")
        };
        div()
            .id(("module-explorer", Module::Database as usize))
            .test_support()
            .size_full()
            .flex()
            .flex_col()
            .bg(palette.background)
            .border_r_1()
            .border_color(palette.border)
            .child(
                div()
                    .id("database-sidebar-header")
                    .test_support()
                    .px_2()
                    .h(WORKSPACE_HEADER_HEIGHT)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(tr("数据库连接")),
                    )
                    .child(
                        table_icon_button(
                            "database-collapse-all",
                            assets::IconName::ChevronsDownUp,
                            "收起全部",
                            true,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.collapse_database_tree(cx))),
                    )
                    .child(
                        table_icon_button("database-pin-sidebar", pin_icon, pin_label, true)
                            .selected(!self.database.sidebar.auto_hide)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.database.sidebar.toggle_pin();
                                if this.database.sidebar.auto_hide {
                                    this.focus_current(window, cx);
                                }
                                this.persist(cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div().px_2().py_1().flex_none().child(
                    Input::new(&self.database.sidebar.search)
                        .id("database-connection-search")
                        .small()
                        .text_size(ui_px(12.))
                        .prefix(action_icon(assets::IconName::Search, true).size(px(13.)))
                        .cleanable(true),
                ),
            )
            .child(
                div()
                    .id("database-connections")
                    .test_support()
                    .track_focus(&self.database.sidebar.tree_focus)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.database.sidebar.scroll)
                    .p_1()
                    .on_drop(cx.listener(|this, payload: &ConnectionDrag, _, cx| {
                        this.move_database_connection(&payload.id, None, cx)
                    }))
                    .children(rows)
                    .when(no_matches, |tree| {
                        tree.child(
                            div()
                                .id("database-search-empty")
                                .test_support()
                                .p_2()
                                .text_size(ui_px(12.))
                                .text_color(palette.muted)
                                .child(tr("没有匹配的连接或分组")),
                        )
                    })
                    .child(
                        div()
                            .id("database-tree-blank")
                            .test_support()
                            .flex_1()
                            .min_h(px(36.))
                            .drag_over::<ConnectionDrag>(move |style, _, _, _| {
                                style.bg(palette.tint)
                            })
                            .context_menu(move |menu, _, _| tree_menu(&view, None, menu)),
                    ),
            )
            .into_any_element()
    }
}
