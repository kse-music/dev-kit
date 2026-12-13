mod objects;
use objects::mysql_folder_actions;

use super::*;
use crate::ui::dialogs;
use gpui_kit::component::WindowExt;
#[cfg(test)]
mod tests;
use devkit::database::catalog::mysql_catalog::{Operator, system_database};

impl DatabaseState {
    pub(super) fn mysql_active_page(
        &self,
        token: u64,
    ) -> Option<(&DatabaseConnection, &TablePage)> {
        let connection = self.connections.get(self.index()?)?;
        let page = connection.browse.tabs.active_table()?;
        (connection.main.connected
            && connection.profile.config.kind().has_cell_filters()
            && page.token == token
            && page.mode == TableMode::Data)
            .then_some((connection, page))
    }
}

impl DatabaseActions<'_> {
    pub(super) fn apply_mysql_find(
        &mut self,
        token: u64,
        find: MysqlFind,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if let Some((connection, page)) = self.database.mysql_active_page(token) {
            let id = connection.profile.id.clone();
            let object = page.object.clone();
            self.set_table_find_visible(token, true, cx);
            self.load_database_table_with_find(
                id,
                object,
                TableMode::Data,
                0,
                TableLoad::Filter(TableFind::Mysql(find)),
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
        cx: &mut Context<Workbench>,
    ) {
        let Some((_, page)) = self.database.mysql_active_page(token) else {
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
                .title(tr("添加筛选条件"))
                .show_cancel(true)
                .cancel_text("取消")
                .ok_text("应用")
                .child(
                    div().flex().flex_col().gap_1().child(tr("字段")).child(
                        div()
                            .id("mysql-filter-column")
                            .test_support()
                            .child(Select::new(&column)),
                    ),
                )
                .child(
                    div().flex().flex_col().gap_1().child(tr("条件")).child(
                        div()
                            .id("mysql-filter-op")
                            .test_support()
                            .child(Select::new(&operator)),
                    ),
                )
                .when(!null, |dialog| {
                    dialog.child(
                        div().flex().flex_col().gap_1().child(tr("比较值")).child(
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
                        this.database_actions()
                            .apply_mysql_find(token, find, window, cx)
                    });
                    true
                })
        });
    }
}

impl DatabaseView<'_> {
    pub(super) fn sql_cell_find_menu(
        view: &WeakEntity<Workbench>,
        token: u64,
        (field, cell): (String, Cell),
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut App,
    ) -> PopupMenu {
        let Some(entity) = view.upgrade() else {
            return menu;
        };
        let Some((connection, page)) = entity.read(cx).database.mysql_active_page(token) else {
            return menu;
        };
        let disabled = page.busy()
            || page.data_pending()
            || connection.browse.operations.changing_object(&page.object);
        let find = page.mysql_find.clone();
        let has_find = !find.filters.is_empty() || !find.order.is_empty();
        let filter_view = view.clone();
        let filter_field = field.clone();
        let base = find.clone();
        let sort_view = view.clone();
        let filter = PopupMenu::build(window, cx, move |mut menu, _, _| {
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
                            this.database_actions().apply_mysql_find(
                                token,
                                next.clone(),
                                window,
                                cx,
                            )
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
                        this.database_actions().mysql_filter_dialog(
                            token,
                            field.clone(),
                            value.clone(),
                            window,
                            cx,
                        )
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
                        this.database_actions()
                            .apply_mysql_find(token, cleared.clone(), window, cx)
                    },
                )
                .disabled(disabled || !removed),
            )
        });
        let order = PopupMenu::build(window, cx, move |mut menu, _, _| {
            for (desc, label) in [(false, "升序"), (true, "降序")] {
                let mut next = find.clone();
                next.order = vec![(field.clone(), desc)];
                menu = menu.item(
                    tree_menu_item(
                        &sort_view,
                        label,
                        assets::IconName::Table,
                        move |this, window, cx| {
                            this.database_actions().apply_mysql_find(
                                token,
                                next.clone(),
                                window,
                                cx,
                            )
                        },
                    )
                    .disabled(disabled),
                );
            }
            menu
        });
        menu.item(PopupMenuItem::submenu("筛选", filter).disabled(disabled))
            .item(PopupMenuItem::submenu("排序", order).disabled(disabled))
            .item(
                tree_menu_item(
                    view,
                    "移除所有筛选和排序",
                    assets::IconName::Eraser,
                    move |this, window, cx| {
                        this.database_actions().apply_mysql_find(
                            token,
                            MysqlFind::default(),
                            window,
                            cx,
                        )
                    },
                )
                .disabled(disabled || !has_find),
            )
    }
}

impl DatabaseConnection {
    fn mysql_drop_available(&self, name: &str, cx: &App) -> bool {
        self.can_manage(cx)
            && !system_database(name)
            && !name.eq_ignore_ascii_case(&self.profile.config.database())
            && !self
                .browse
                .tabs
                .tables
                .iter()
                .any(|t| t.object.database.eq_ignore_ascii_case(name))
            && !self
                .browse
                .tabs
                .designs
                .values()
                .any(|t| t.database.eq_ignore_ascii_case(name))
            && !self
                .query_tabs
                .keys()
                .any(|i| self.queries.current[i].database.eq_ignore_ascii_case(name))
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
                    this.database_actions()
                        .mysql_database_form(create.clone(), None, window, cx);
                },
            )
            .disabled(!self.main.connected || !self.can_manage(cx)),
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
                            this.database_actions().mysql_database_request(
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
                            if !drop
                                .connection(&this.database)
                                .is_some_and(|c| c.mysql_drop_available(&drop.table.database, cx))
                            {
                                return;
                            }
                            let answer = dialogs::confirm(
                                "删除数据库",
                                "将永久删除该数据库及其中的所有表和记录。",
                                Some("取消"),
                                "删除数据库",
                                window,
                                cx,
                            );
                            let target = drop.clone();
                            cx.spawn_in(window, async move |view, cx| {
                                if answer.await.unwrap_or(false) {
                                    let _ = view.update_in(cx, |this, window, cx| {
                                        this.database_actions().mysql_database_request(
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
        menu = menu.separator();
        if let Some(database) = database {
            menu = menu.item(self.new_query_item(view, database));
        }
        menu.item(self.sql_script_item(view, database))
            .item(self.catalog_refresh_item(view, database))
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
                    if open.connection(&this.database).is_some() {
                        this.database.select_connection(&open.connection);
                        this.database_actions().open_database_table(
                            open.connection.clone(),
                            open.table.clone(),
                            window,
                            cx,
                        );
                    }
                },
            ));
        }
        target.mysql_object_actions(self, view, menu, kind)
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
                if target.connection(&this.database).is_some() {
                    this.database_actions().show_object_definition(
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

impl DatabaseView<'_> {
    pub(super) fn mysql_folder_menu(
        &self,
        row: impl ContextMenuExt + IntoElement + 'static,
        connection: &DatabaseConnection,
        node: &Node,
        tree: bool,
        cx: &mut Context<Workbench>,
    ) -> AnyElement {
        let Object::Folder { database, section } = &node.object else {
            return row.into_any_element();
        };
        let view = cx.entity().downgrade();
        let db = database.clone();
        let section = section.clone();
        let id = connection.profile.id.clone();
        let selection_id = id.clone();
        let object = node.object.clone();
        let selection = object.clone();
        row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, _, window, cx| {
                if tree {
                    this.database_actions().select_database_object(
                        selection_id.clone(),
                        selection.clone(),
                        false,
                        window,
                        cx,
                    );
                }
            }),
        )
        .context_menu(move |menu, _, cx| {
            let Some(entity) = view.upgrade() else {
                return menu;
            };
            let wb = entity.read(cx);
            let Some(i) = wb.database.connection_index(&id) else {
                return menu;
            };
            mysql_folder_actions(&view, menu, &wb.database.connections[i], &db, &section)
        })
        .into_any_element()
    }
}

impl DatabaseActions<'_> {
    pub(super) fn open_mysql_item(
        &mut self,
        id: &str,
        db: &str,
        section: &Section,
        procedure: bool,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Workbench>,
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

    fn mysql_database_form(
        &mut self,
        target: TableTarget,
        options: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if target.connection(self.database).is_none() {
            return;
        }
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
            "字符集和排序规则留空时使用服务器默认值。"
        } else {
            "修改数据库默认值，供后续新建对象使用。"
        };
        object_form(
            if create {
                "新建数据库"
            } else {
                "编辑数据库"
            },
            Some(detail),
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
                this.database_actions().mysql_database_request(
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
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target.connection(self.database) else {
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
            self.status.message = "请先完成当前操作，删除库前请关闭该库的表和查询标签。".into();
            self.status.error = true;
            cx.notify();
            return;
        }
        let Some(browser) = &connection.browse.session else {
            return;
        };
        let response = match browser.load(BrowseRequest::Mysql(request)) {
            Ok(r) => r,
            Err(e) => {
                self.status.message = format!("{e:#}");
                self.status.error = true;
                cx.notify();
                return;
            }
        };
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.connections[index]
            .browse
            .operations
            .changing_table = Some(TableRef {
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
                if target.connection(&this.database).is_none() {
                    return;
                }
                let index = this.database.connection_index(&target.connection).unwrap();
                this.database.connections[index]
                    .browse
                    .operations
                    .changing_table = None;
                match reply {
                    Ok(BrowseReply::Names(v)) if v.len() == 2 => {
                        if this.database.active.as_ref() == Some(&target.connection) {
                            let [charset, collation] = v.try_into().unwrap();
                            this.database_actions().mysql_database_form(
                                target,
                                Some((charset, collation)),
                                window,
                                cx,
                            );
                        }
                    }
                    Ok(BrowseReply::TableChanged) => {
                        this.status.message = format!("已更新数据库目录 · {name}");
                        this.status.error = false;
                        this.database_actions().load_database_catalog(
                            target.connection,
                            None,
                            window,
                            cx,
                        );
                    }
                    r => {
                        this.status.message = r.err().map_or_else(
                            || "数据库返回了不匹配的结果".into(),
                            |e| format!("{e:#}"),
                        );
                        this.status.error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
