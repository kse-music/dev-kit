use super::*;
use crate::ui::dialogs;
use gpui_kit::component::WindowExt;
#[cfg(test)]
#[path = "database_mysql_tests.rs"]
mod tests;
use devkit::database::catalog::mysql_catalog::{Operator, system_database};

impl Workbench {
    fn mysql_active_page(&self, token: u64) -> Option<(&DatabaseConnection, &TablePage)> {
        let connection = self.database.connections.get(self.database.index()?)?;
        let page = connection
            .browse
            .tables
            .get(connection.browse.active_table()?)?;
        (connection.main.connected
            && connection.profile.config.kind().has_cell_filters()
            && page.token == token
            && page.mode == TableMode::Data)
            .then_some((connection, page))
    }

    fn apply_mysql_find(
        &mut self,
        token: u64,
        find: MysqlFind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((connection, page)) = self.mysql_active_page(token) {
            self.load_database_table_with_find(
                connection.profile.id.clone(),
                page.object.clone(),
                TableMode::Data,
                0,
                Some(TableFind::Mysql(find)),
                window,
                cx,
            );
        }
    }

    fn mysql_filter_dialog(
        &mut self,
        token: u64,
        field: String,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_, page)) = self.mysql_active_page(token) else {
            return;
        };
        let columns: Vec<SharedString> = page
            .grid
            .read(cx)
            .delegate()
            .data
            .columns
            .iter()
            .cloned()
            .map(Into::into)
            .collect();
        let selected = columns
            .iter()
            .position(|name| name.as_ref() == field)
            .unwrap_or(0);
        let column =
            cx.new(|cx| SelectState::new(columns, Some(IndexPath::new(selected)), window, cx));
        let operators = Operator::ALL
            .into_iter()
            .map(|op| SharedString::from(op.label()))
            .chain(["IS NULL".into(), "IS NOT NULL".into()])
            .collect::<Vec<_>>();
        let operator =
            cx.new(|cx| SelectState::new(operators, Some(IndexPath::new(0)), window, cx));
        let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let title = page.object.label();
        let find = page.mysql_find.clone();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |dialog, _, cx| {
            let column = column.clone();
            let operator = operator.clone();
            let input = input.clone();
            let find = find.clone();
            let view = view.clone();
            let null = operator
                .read(cx)
                .selected_value()
                .is_some_and(|s| s.starts_with("IS "));
            dialog
                .title("添加筛选条件")
                .description(title.clone())
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text("应用")
                .child(
                    div().flex().flex_col().gap_1().child("字段").child(
                        div()
                            .id("mysql-filter-column")
                            .test_support()
                            .child(Select::new(&column)),
                    ),
                )
                .child(
                    div().flex().flex_col().gap_1().child("条件").child(
                        div()
                            .id("mysql-filter-op")
                            .test_support()
                            .child(Select::new(&operator)),
                    ),
                )
                .when(!null, |dialog| {
                    dialog.child(
                        div().flex().flex_col().gap_1().child("比较值").child(
                            div()
                                .id("mysql-filter-value")
                                .test_support()
                                .child(Input::new(&input)),
                        ),
                    )
                })
                .on_ok(move |_, window, cx| {
                    let Some(field) = column.read(cx).selected_value().map(ToString::to_string)
                    else {
                        return false;
                    };
                    let Some(label) = operator.read(cx).selected_value() else {
                        return false;
                    };
                    let (op, value) = match label.as_ref() {
                        "IS NULL" => (Operator::Equal, Cell::Null),
                        "IS NOT NULL" => (Operator::NotEqual, Cell::Null),
                        label => {
                            let Some(op) = Operator::ALL.into_iter().find(|op| op.label() == label)
                            else {
                                return false;
                            };
                            (op, Cell::Text(input.read(cx).value().to_string()))
                        }
                    };
                    let mut find = find.clone();
                    find.filters.push((field, op, value));
                    let _ = view.update(cx, |this, cx| {
                        this.apply_mysql_find(token, find, window, cx)
                    });
                    true
                })
        });
    }

    pub(super) fn mysql_find_bar(&self, table: &TablePage, cx: &mut Context<Self>) -> AnyElement {
        let token = table.token;
        let grid = table.grid.read(cx);
        let columns = &grid.delegate().data.columns;
        let selected = grid.selected_cell().map(|(_, c)| c).unwrap_or(0);
        let column = columns.get(selected).cloned().unwrap_or_default();
        let disabled = table.busy || table.data_pending();
        let mut summary = table
            .mysql_find
            .filters
            .iter()
            .map(|(field, op, value)| format!("{field} {} {}", op.label(), value.text()))
            .collect::<Vec<_>>();
        if let Some((column, desc)) = &table.mysql_find.order {
            summary.push(format!("{column} {}", if *desc { "降序" } else { "升序" }));
        }
        div()
            .flex()
            .gap_2()
            .items_center()
            .px_3()
            .py_1()
            .child(
                Button::new("mysql-add-filter")
                    .label("添加筛选条件…")
                    .small()
                    .disabled(disabled || columns.is_empty())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.mysql_filter_dialog(token, column.clone(), String::new(), window, cx)
                    })),
            )
            .when(!summary.is_empty(), |bar| {
                bar.child(
                    Button::new("mysql-reset-find")
                        .label("清除筛选和排序")
                        .small()
                        .disabled(disabled)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_mysql_find(token, MysqlFind::default(), window, cx)
                        })),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(px(12.))
                        .child(summary.join(" · ")),
                )
            })
            .into_any_element()
    }

    pub(in crate::ui::database) fn mysql_grid_menu(
        view: &WeakEntity<Workbench>,
        token: u64,
        row: usize,
        column: usize,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let Some((connection, page)) = entity.read(cx).mysql_active_page(token) else {
            return menu;
        };
        let grid = page.grid.read(cx);
        let data = &grid.delegate().data;
        let Some(cell) = data.rows.get(row).and_then(|r| r.get(column)).cloned() else {
            return menu;
        };
        let field = data.columns[column].clone();
        let target = TableTarget::new(connection, &page.object);
        let editable = page.draft.as_ref().is_some_and(|d| d.editable(row, column))
            && !page.busy
            && !page.uncertain;
        let disabled =
            page.busy || page.data_pending() || connection.browse.changing_object(&page.object);
        let writable = page
            .draft
            .as_ref()
            .is_some_and(|d| d.metadata.read_only_reason.is_none())
            && !page.busy
            && !page.uncertain
            && page.editor.is_none();
        let delete = writable
            && page
                .draft
                .as_ref()
                .is_some_and(|d| !d.metadata.primary_key.is_empty());
        let marked = page
            .draft
            .as_ref()
            .is_some_and(|d| d.marks().get(row) == Some(&3));
        let find = page.mysql_find.clone();
        let copy = cell.text();
        let field_copy = field.clone();
        let filter_view = view.clone();
        let filter_field = field.clone();
        let base = find.clone();
        let sort_view = view.clone();
        let refresh = view.clone();
        let mut menu = menu;
        for (label, value) in [
            ("设置为空字符串", Cell::Text(String::new())),
            ("设置为 NULL", Cell::Null),
        ] {
            menu = menu.item(
                tree_menu_item(
                    view,
                    label,
                    assets::IconName::SquarePen,
                    move |this, _, cx| this.stage_mysql_cell(token, row, column, value.clone(), cx),
                )
                .disabled(!editable || !writable),
            );
        }
        menu.item(
            tree_menu_item(
                view,
                "编辑单元格…",
                assets::IconName::SquarePen,
                move |this, window, cx| {
                    if this.mysql_active_page(token).is_some() {
                        this.open_database_cell(
                            &target.connection,
                            &target.table,
                            row,
                            column,
                            window,
                            cx,
                        );
                    }
                },
            )
            .disabled(!editable),
        )
        .item(
            tree_menu_item(
                view,
                "新增记录",
                assets::IconName::Plus,
                move |this, window, cx| {
                    if this.mysql_active_page(token).is_some() {
                        this.add_database_row(window, cx);
                    }
                },
            )
            .disabled(!writable),
        )
        .item(
            tree_menu_item(
                view,
                if marked {
                    "撤销删除"
                } else {
                    "删除记录"
                },
                assets::IconName::Trash,
                move |this, _, cx| {
                    if this.mysql_active_page(token).is_some() {
                        this.toggle_database_row_delete(row, cx);
                    }
                },
            )
            .disabled(!delete),
        )
        .item(tree_menu_item(
            view,
            "复制",
            assets::IconName::Copy,
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone())),
        ))
        .item(tree_menu_item(
            view,
            "复制字段名称",
            assets::IconName::Copy,
            move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(field_copy.clone())),
        ))
        .separator()
        .submenu("筛选", window, cx, move |mut menu, _, _| {
            for op in Operator::ALL {
                let mut next = base.clone();
                next.filters.push((filter_field.clone(), op, cell.clone()));
                let unavailable = disabled
                    || (matches!(cell, Cell::Null)
                        && !matches!(op, Operator::Equal | Operator::NotEqual))
                    || (matches!(op, Operator::Contains | Operator::NotContains)
                        && !matches!(cell, Cell::Text(_)));
                menu = menu.item(
                    tree_menu_item(
                        &filter_view,
                        op.label(),
                        assets::IconName::Search,
                        move |this, window, cx| {
                            this.apply_mysql_find(token, next.clone(), window, cx)
                        },
                    )
                    .disabled(unavailable),
                );
            }
            let field = filter_field.clone();
            let value = cell.text();
            let mut cleared = base.clone();
            cleared.filters.retain(|(f, _, _)| f != &field);
            let removed = cleared.filters.len() != base.filters.len();
            menu.item(
                tree_menu_item(
                    &filter_view,
                    "自定义筛选…",
                    assets::IconName::SquarePen,
                    move |this, window, cx| {
                        this.mysql_filter_dialog(token, field.clone(), value.clone(), window, cx)
                    },
                )
                .disabled(disabled),
            )
            .item(
                tree_menu_item(
                    &filter_view,
                    "移除此字段筛选",
                    assets::IconName::Eraser,
                    move |this, window, cx| {
                        this.apply_mysql_find(token, cleared.clone(), window, cx)
                    },
                )
                .disabled(disabled || !removed),
            )
        })
        .submenu("排序", window, cx, move |mut menu, _, _| {
            for (desc, label) in [(false, "升序"), (true, "降序")] {
                let mut next = find.clone();
                next.order = Some((field.clone(), desc));
                menu = menu.item(
                    tree_menu_item(
                        &sort_view,
                        label,
                        assets::IconName::Table,
                        move |this, window, cx| {
                            this.apply_mysql_find(token, next.clone(), window, cx)
                        },
                    )
                    .disabled(disabled),
                );
            }
            menu
        })
        .item(
            tree_menu_item(
                view,
                "移除所有筛选和排序",
                assets::IconName::Eraser,
                move |this, window, cx| {
                    this.apply_mysql_find(token, MysqlFind::default(), window, cx)
                },
            )
            .disabled(disabled),
        )
        .item(
            tree_menu_item(
                &refresh,
                "刷新",
                assets::IconName::RefreshCw,
                move |this, window, cx| {
                    if this.mysql_active_page(token).is_some() {
                        this.refresh_database_table(0, window, cx);
                    }
                },
            )
            .disabled(disabled),
        )
    }
}

impl DatabaseConnection {
    pub(super) fn mysql_server_queries(&self) -> Node {
        let mut node = Node::new(Object::Folder {
            database: String::new(),
            section: Section::Queries,
        });
        node.children = self.query_nodes("");
        node.loaded = true;
        node
    }

    fn mysql_drop_available(&self, name: &str, cx: &App) -> bool {
        self.can_manage(cx)
            && !system_database(name)
            && !name.eq_ignore_ascii_case(&self.profile.config.database())
            && !self
                .browse
                .tables
                .iter()
                .any(|t| t.object.database.eq_ignore_ascii_case(name))
            && !self
                .browse
                .designs
                .values()
                .any(|t| t.database.eq_ignore_ascii_case(name))
            && !self
                .query_tabs
                .keys()
                .any(|i| self.drafts[*i].database.eq_ignore_ascii_case(name))
    }

    pub(super) fn mysql_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        database: Option<&str>,
        cx: &App,
    ) -> PopupMenu {
        let scope = database.map(str::to_owned);
        let db = scope
            .clone()
            .unwrap_or_else(|| self.profile.config.database());
        let target = TableTarget::new(
            self,
            &TableRef {
                database: db.clone(),
                schema: None,
                name: String::new(),
            },
        );
        let create = target.clone();
        let mut menu = menu.separator().item(
            tree_menu_item(
                view,
                "新建数据库…",
                assets::IconName::FilePlus,
                move |this, window, cx| {
                    this.mysql_database_form(create.clone(), None, window, cx);
                },
            )
            .disabled(!self.can_manage(cx)),
        );
        if database.is_some() {
            let edit = target.clone();
            let drop = target.clone();
            menu = menu
                .item(
                    tree_menu_item(
                        view,
                        "编辑数据库…",
                        assets::IconName::SquarePen,
                        move |this, window, cx| {
                            this.mysql_database_request(
                                edit.clone(),
                                MysqlRequest::DatabaseOptions(edit.table.database.clone()),
                                window,
                                cx,
                            );
                        },
                    )
                    .disabled(!self.can_manage(cx) || system_database(&db)),
                )
                .item(
                    tree_menu_item(
                        view,
                        "删除数据库",
                        assets::IconName::Trash,
                        move |this, window, cx| {
                            let Some(c) = drop
                                .connection(this)
                                .filter(|c| c.mysql_drop_available(&drop.table.database, cx))
                            else {
                                return;
                            };
                            let detail = format!(
                                "{} · {}\n将永久删除该数据库及其中的所有表和记录。",
                                c.profile.name, drop.table.database
                            );
                            let answer = dialogs::confirm(
                                "删除数据库",
                                detail,
                                Some("取消"),
                                "删除数据库",
                                window,
                                cx,
                            );
                            let target = drop.clone();
                            cx.spawn_in(window, async move |view, cx| {
                                if answer.await.unwrap_or(false) {
                                    let _ = view.update_in(cx, |this, window, cx| {
                                        this.mysql_database_request(
                                            target.clone(),
                                            MysqlRequest::DropDatabase(
                                                target.table.database.clone(),
                                            ),
                                            window,
                                            cx,
                                        );
                                    });
                                }
                            })
                            .detach();
                        },
                    )
                    .disabled(!self.mysql_drop_available(&db, cx)),
                );
        }
        let script = target.clone();
        menu.separator()
            .item(self.new_query_item(view, &db))
            .item(tree_menu_item(
                view,
                "打开 SQL 文件…",
                assets::IconName::FileCode,
                move |this, window, cx| {
                    this.open_sql_script(script.clone(), window, cx);
                },
            ))
            .item(
                tree_menu_item(
                    view,
                    "刷新",
                    assets::IconName::RefreshCw,
                    move |this, window, cx| {
                        if target.connection(this).is_some() {
                            this.load_database_catalog(
                                target.connection.clone(),
                                scope.clone().map(Object::Database),
                                window,
                                cx,
                            );
                        }
                    },
                )
                .disabled(self.browse.working()),
            )
    }

    pub(super) fn mysql_item_menu(
        &self,
        view: &WeakEntity<Workbench>,
        mut menu: PopupMenu,
        database: &str,
        section: &Section,
        procedure: bool,
        name: &str,
    ) -> PopupMenu {
        let target = TableTarget::new(
            self,
            &TableRef {
                database: database.into(),
                schema: None,
                name: name.into(),
            },
        );
        let kind = if *section == Section::Views {
            DefinitionKind::View
        } else if procedure {
            DefinitionKind::Procedure
        } else {
            DefinitionKind::Function
        };
        if kind == DefinitionKind::View {
            let open = target.clone();
            menu = menu.item(tree_menu_item(
                view,
                "打开视图",
                assets::IconName::FolderOpen,
                move |this, window, cx| {
                    if open.connection(this).is_some() {
                        this.database.select_connection(&open.connection);
                        this.open_database_table(
                            open.connection.clone(),
                            open.table.clone(),
                            window,
                            cx,
                        );
                    }
                },
            ));
        }
        menu.item(target.mysql_definition_item(view, kind))
    }
}

impl TableTarget {
    pub(super) fn mysql_definition_item(
        &self,
        view: &WeakEntity<Workbench>,
        kind: DefinitionKind,
    ) -> PopupMenuItem {
        let target = self.clone();
        tree_menu_item(
            view,
            match kind {
                DefinitionKind::Table => "查看建表 SQL",
                DefinitionKind::View => "查看视图定义",
                DefinitionKind::Function => "查看函数定义",
                DefinitionKind::Procedure => "查看存储过程定义",
            },
            assets::IconName::FileCode,
            move |this, window, cx| {
                if target.connection(this).is_some() {
                    this.show_object_definition(
                        &target.connection,
                        &target.table.label(),
                        BrowseRequest::Mysql(MysqlRequest::Definition {
                            object: target.table.clone(),
                            kind,
                        }),
                        window,
                        cx,
                    );
                }
            },
        )
    }
}

impl Workbench {
    pub(super) fn mysql_folder_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        node: &Node,
        tree: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Object::Folder { database, section } = &node.object else {
            return row.into_any_element();
        };
        let items: &[(&str, &str)] = match section {
            Section::Views => &[("新建视图…", "CREATE VIEW `new_view` AS\nSELECT 1 AS value;")],
            Section::Functions => &[
                (
                    "新建函数…",
                    "CREATE FUNCTION `new_function`() RETURNS INT\nDETERMINISTIC RETURN 1;",
                ),
                (
                    "新建存储过程…",
                    "CREATE PROCEDURE `new_procedure`()\nSELECT 1;",
                ),
            ],
            _ => return row.into_any_element(),
        };
        let view = cx.entity().downgrade();
        let db = database.clone();
        let id = connection.profile.id.clone();
        let selection_id = id.clone();
        let object = node.object.clone();
        let selection = object.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if tree {
                    this.toggle_database_object(
                        selection_id.clone(),
                        selection.clone(),
                        false,
                        window,
                        cx,
                    );
                }
            }),
        )
        .context_menu(move |mut menu, _, _| {
            for &(label, sql) in items {
                let id = id.clone();
                let db = db.clone();
                menu = menu.item(tree_menu_item(
                    &view,
                    label,
                    assets::IconName::FilePlus,
                    move |this, window, cx| {
                        this.new_database_query_with_text(&id, &db, None, sql.into(), window, cx)
                    },
                ));
            }
            let object = object.clone();
            let id = id.clone();
            menu.item(tree_menu_item(
                &view,
                "刷新",
                assets::IconName::RefreshCw,
                move |this, window, cx| {
                    this.load_database_catalog(id.clone(), Some(object.clone()), window, cx)
                },
            ))
        })
        .into_any_element()
    }

    pub(super) fn open_mysql_item(
        &mut self,
        id: &str,
        db: &str,
        section: &Section,
        procedure: bool,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let object = TableRef {
            database: db.into(),
            schema: None,
            name: name.into(),
        };
        if *section == Section::Views {
            self.open_database_table(id.into(), object, window, cx);
        } else {
            let title = object.label();
            self.show_object_definition(
                id,
                &title,
                BrowseRequest::Mysql(MysqlRequest::Definition {
                    object,
                    kind: if procedure {
                        DefinitionKind::Procedure
                    } else {
                        DefinitionKind::Function
                    },
                }),
                window,
                cx,
            );
        }
    }

    pub(super) fn open_sql_script(
        &mut self,
        target: TableTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let prompt = dialogs::open_file("选择 UTF-8 SQL 文件", cx);
        cx.spawn_in(window, async move |view, cx| {
            let result = match prompt.await {
                Ok(Some(path)) => {
                    cx.background_executor()
                        .spawn(async move {
                            std::fs::read_to_string(path).context("无法读取 UTF-8 SQL 文件")
                        })
                        .await
                }
                Ok(None) => return,
                Err(error) => Err(error),
            };
            let _ = view.update_in(cx, |this, window, cx| {
                if target.connection(this).is_none() {
                    return;
                }
                match result {
                    Ok(sql) => this.new_database_query_with_text(
                        &target.connection,
                        &target.table.database,
                        None,
                        sql.trim_start_matches('\u{feff}').to_owned(),
                        window,
                        cx,
                    ),
                    Err(error) => {
                        this.status = format!("{error:#}");
                        this.status_error = true;
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn mysql_database_form(
        &mut self,
        target: TableTarget,
        options: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let create = options.is_none();
        let (charset, collation) = options.unwrap_or_default();
        let mut fields = Vec::new();
        if create {
            fields.push(("mysql-db-name", "数据库名", String::new()));
        }
        fields.extend([
            ("mysql-db-charset", "默认字符集", charset),
            ("mysql-db-collation", "默认排序规则", collation),
        ]);
        let detail = if create {
            format!(
                "{} · 字符集和排序规则留空时使用服务器默认值。",
                connection.profile.name
            )
        } else {
            format!(
                "{} · {} · 修改数据库默认值，供后续新建对象使用。",
                connection.profile.name, target.table.database
            )
        };
        object_form(
            if create {
                "新建数据库"
            } else {
                "编辑数据库"
            },
            detail,
            fields,
            false,
            move |this, mut values, _, window, cx| {
                let name = if create {
                    values.remove(0)
                } else {
                    target.table.database.clone()
                };
                anyhow::ensure!(
                    !name.trim().is_empty()
                        && name.chars().count() <= 64
                        && !name.contains('\0')
                        && !system_database(&name),
                    "请输入有效的非系统数据库名"
                );
                let [charset, collation] = values.try_into().unwrap();
                this.mysql_database_request(
                    target.clone(),
                    MysqlRequest::SaveDatabase {
                        name,
                        create,
                        charset,
                        collation,
                    },
                    window,
                    cx,
                );
                Ok(())
            },
            window,
            cx,
        );
    }

    fn mysql_database_request(
        &mut self,
        target: TableTarget,
        request: MysqlRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(connection) = target.connection(self) else {
            return;
        };
        let name = match &request {
            MysqlRequest::DatabaseOptions(name)
            | MysqlRequest::DropDatabase(name)
            | MysqlRequest::SaveDatabase { name, .. } => name.clone(),
            _ => return,
        };
        if !connection.can_manage(cx)
            || (matches!(request, MysqlRequest::DropDatabase(_))
                && !connection.mysql_drop_available(&name, cx))
        {
            self.status = "请先完成当前操作，删除库前请关闭该库的表和查询标签。".into();
            self.status_error = true;
            cx.notify();
            return;
        }
        let Some(browser) = &connection.browse.session else {
            return;
        };
        let response = match browser.load(BrowseRequest::Mysql(request)) {
            Ok(r) => r,
            Err(e) => {
                self.status = format!("{e:#}");
                self.status_error = true;
                cx.notify();
                return;
            }
        };
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.connections[index].browse.changing_table = Some(TableRef {
            database: name.clone(),
            schema: None,
            name: String::new(),
        });
        cx.notify();
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context("会话退出，请刷新数据库目录核对结果")
                .and_then(|r| r);
            let _ = view.update_in(cx, |this, window, cx| {
                if target.connection(this).is_none() {
                    return;
                }
                let index = this.database.connection_index(&target.connection).unwrap();
                this.database.connections[index].browse.changing_table = None;
                match reply {
                    Ok(BrowseReply::Names(v)) if v.len() == 2 => {
                        if this.database.active.as_ref() == Some(&target.connection) {
                            let [charset, collation] = v.try_into().unwrap();
                            this.mysql_database_form(
                                target,
                                Some((charset, collation)),
                                window,
                                cx,
                            );
                        }
                    }
                    Ok(BrowseReply::TableChanged) => {
                        this.status = format!("已更新数据库目录 · {name}");
                        this.status_error = false;
                        this.load_database_catalog(target.connection, None, window, cx);
                    }
                    r => {
                        this.status = r.err().map_or_else(
                            || "数据库返回了不匹配的结果".into(),
                            |e| format!("{e:#}"),
                        );
                        this.status_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
