use crate::ui::database::browser::*;
use crate::ui::dialogs;
use devkit::database::catalog::mysql_catalog::system_database;

pub(super) fn mysql_folder_actions(
    view: &WeakEntity<Workbench>,
    mut menu: PopupMenu,
    connection: &DatabaseConnection,
    database: &str,
    section: &Section,
) -> PopupMenu {
    let Some(class) = CatalogClass::from_section(section) else {
        return menu;
    };
    menu = menu.item(connection.catalog_create_item(view, database, None, class));
    if class == CatalogClass::Function {
        menu = menu.item(connection.catalog_create_item(
            view,
            database,
            None,
            CatalogClass::Procedure,
        ));
    }
    let id = connection.profile.id.clone();
    let folder = Object::Folder {
        database: database.to_owned(),
        section: section.clone(),
    };
    menu.item(tree_menu_item(
        view,
        "刷新",
        assets::IconName::RefreshCw,
        move |wb, w, cx| {
            wb.load_database_catalog(id.clone(), Some(folder.clone()), w, cx);
        },
    ))
}

fn mysql_object_labels(kind: DefinitionKind) -> (&'static str, &'static str, &'static str) {
    match kind {
        DefinitionKind::View => ("设计视图", "删除视图", ""),
        DefinitionKind::Function => ("设计函数", "删除函数", "运行函数"),
        DefinitionKind::Procedure => ("设计存储过程", "删除存储过程", "运行存储过程"),
        DefinitionKind::Table => unreachable!("expected a view or routine"),
    }
}

impl TableTarget {
    fn mysql_object(&self, kind: DefinitionKind) -> (Object, Object) {
        let section = if kind == DefinitionKind::View {
            Section::Views
        } else {
            Section::Functions
        };
        let folder = Object::Folder {
            database: self.table.database.clone(),
            section: section.clone(),
        };
        let object = Object::CatalogItem {
            database: self.table.database.clone(),
            section,
            procedure: kind == DefinitionKind::Procedure,
            name: self.table.name.clone(),
        };
        (folder, object)
    }

    fn can_drop_mysql_object(&self, c: &DatabaseConnection, kind: DefinitionKind) -> bool {
        !system_database(&self.table.database)
            && self.can_change(c)
            && c.catalog_scope_ready(Some(&self.table.database))
            && Node::find(&c.browse.nodes, &self.mysql_object(kind).1).is_some()
    }

    pub(in crate::ui::database::browser) fn mysql_object_actions(
        &self,
        c: &DatabaseConnection,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        kind: DefinitionKind,
    ) -> PopupMenu {
        let (design, delete, run) = mysql_object_labels(kind);
        let target = self.clone();
        let edit = target.clone();
        let menu = menu
            .item(tree_menu_item(
                view,
                design,
                assets::IconName::SquarePen,
                move |wb, w, cx| {
                    wb.mysql_object_query(edit.clone(), kind, false, w, cx);
                },
            ))
            .item(self.mysql_definition_item(view, kind))
            .item(
                tree_menu_item(view, delete, assets::IconName::Trash, move |wb, w, cx| {
                    wb.confirm_drop_mysql_object(target.clone(), kind, w, cx);
                })
                .disabled(!self.can_drop_mysql_object(c, kind)),
            )
            .separator();
        let menu = if kind == DefinitionKind::View {
            self.sql_view_export_item(view, menu, c)
        } else {
            let target = self.clone();
            menu.item(tree_menu_item(
                view,
                run,
                assets::IconName::Play,
                move |wb, w, cx| {
                    wb.mysql_object_query(target.clone(), kind, true, w, cx);
                },
            ))
        };
        let section = if kind == DefinitionKind::View {
            Section::Views
        } else {
            Section::Functions
        };
        mysql_folder_actions(view, menu.separator(), c, &self.table.database, &section)
    }
}

impl Workbench {
    pub(in crate::ui::database::browser) fn mysql_delete_shortcut(
        &mut self,
        surface: TableSurface,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !surface.focus(&self.database).is_focused(w) {
            return false;
        }
        let Some(index) = self.database.index() else {
            return false;
        };
        let connection = &self.database.connections[index];
        if connection.profile.config.kind() != DriverKind::Mysql {
            return false;
        }
        let selected = match surface {
            TableSurface::Tree => &connection.browse.selected,
            TableSurface::List => &connection.browse.list_selection,
        };
        let Some(Object::CatalogItem {
            database,
            section,
            procedure,
            name,
        }) = selected
        else {
            return false;
        };
        let kind = if *section == Section::Views {
            DefinitionKind::View
        } else if *procedure {
            DefinitionKind::Procedure
        } else {
            DefinitionKind::Function
        };
        let target = TableTarget::new(
            connection,
            &TableRef {
                database: database.clone(),
                schema: None,
                name: name.clone(),
            },
        );
        self.confirm_drop_mysql_object(target, kind, w, cx);
        true
    }

    pub(in crate::ui::database::browser) fn mysql_object_query(
        &mut self,
        target: TableTarget,
        kind: DefinitionKind,
        run: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = target.connection(self) else {
            return;
        };
        let object = target.mysql_object(kind).1;
        if c.browse.pg_function_loading || Node::find(&c.browse.nodes, &object).is_none() {
            return;
        }
        let request = if run {
            MysqlRequest::RoutineCall {
                object: target.table.clone(),
                kind,
            }
        } else {
            MysqlRequest::Definition {
                object: target.table.clone(),
                kind,
            }
        };
        let Some(browser) = &c.browse.session else {
            return;
        };
        let definition = browser.load(BrowseRequest::Mysql(request));
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.connections[index].browse.pg_function_loading = true;
        cx.spawn_in(w, async move |view, cx| {
            let result = async {
                let reply = definition?.await.context("读取对象定义时浏览会话退出")??;
                let BrowseReply::Definition(sql) = reply else { anyhow::bail!("没有返回 SQL 定义"); };
                if run { return Ok(sql); }
                if kind == DefinitionKind::View {
                    let body = sql.strip_prefix("CREATE ").context("无法识别 MySQL 返回的视图定义")?;
                    return Ok(format!("ALTER {};", body.trim_end_matches(';')));
                }
                let name = target.table.qualified_name(DriverKind::Mysql)?;
                Ok(format!(
                    "-- MySQL 修改例程体需要重建。核对新定义及权限后，按需取消下一行的注释。\n-- DROP {} {name};\n{};",
                    kind.keyword(), sql.trim_end_matches(';')
                ))
            }.await;
            let _ = view.update_in(cx, |wb, w, cx| {
                if target.connection(wb).is_none() { return; }
                let index = wb.database.connection_index(&target.connection).unwrap();
                let browse = &mut wb.database.connections[index].browse;
                browse.pg_function_loading = false;
                if Node::find(&browse.nodes, &object).is_none() || wb.database.index() != Some(index) {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(sql) if !run => {
                        let class = if kind == DefinitionKind::View { CatalogClass::View } else { CatalogClass::Function };
                        wb.open_catalog_draft(&target.connection, &target.table.database, None, class, sql, w, cx);
                    }
                    Ok(sql) => wb.new_database_query_with_text(&target.connection, &target.table.database, None, sql, w, cx),
                    Err(error) => {
                        wb.status = format!("读取对象失败 · {error:#}");
                        wb.status_error = true;
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    pub(in crate::ui::database::browser) fn confirm_drop_mysql_object(
        &mut self,
        target: TableTarget,
        kind: DefinitionKind,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = target
            .connection(self)
            .filter(|c| target.can_drop_mysql_object(c, kind))
        else {
            return;
        };
        if self.database.table_change_prompt {
            return;
        }
        let (_, label, _) = mysql_object_labels(kind);
        let detail = format!("删除「{} · {}」？", c.profile.name, target.table.label());
        self.database.table_change_prompt = true;
        let answer = dialogs::confirm(label, detail, Some("取消"), label, w, cx);
        cx.spawn_in(w, async move |view, cx| {
            let confirmed = answer.await == Ok(true);
            let _ = view.update_in(cx, |wb, w, cx| {
                wb.database.table_change_prompt = false;
                if confirmed {
                    wb.drop_mysql_object(target, kind, label, w, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn drop_mysql_object(
        &mut self,
        target: TableTarget,
        kind: DefinitionKind,
        label: &'static str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = (|| {
            let c = target
                .connection(self)
                .filter(|c| target.can_drop_mysql_object(c, kind))
                .context("目标状态已改变，请重新选择")?;
            c.browse
                .session
                .as_ref()
                .context("浏览会话已关闭")?
                .load(BrowseRequest::Mysql(MysqlRequest::DropObject {
                    object: target.table.clone(),
                    kind,
                }))
        })();
        let response = match result {
            Ok(response) => response,
            Err(e) => {
                self.status = format!("{label}失败 · {e:#}");
                self.status_error = true;
                cx.notify();
                return;
            }
        };
        let index = self.database.connection_index(&target.connection).unwrap();
        self.database.connections[index].browse.changing_table = Some(target.table.clone());
        cx.spawn_in(w, async move |view, cx| {
            let result = response
                .await
                .context("浏览会话退出，删除结果未确认，请刷新核对")
                .and_then(|r| r);
            let _ = view.update_in(cx, |wb, w, cx| {
                if target.connection(wb).is_none() {
                    return;
                }
                let index = wb.database.connection_index(&target.connection).unwrap();
                let browse = &mut wb.database.connections[index].browse;
                browse.changing_table = None;
                match result {
                    Ok(BrowseReply::TableChanged) => {
                        let (folder, object) = target.mysql_object(kind);
                        if browse.selected.as_ref() == Some(&object) {
                            browse.selected = Some(folder.clone());
                        }
                        if browse.list_selection.as_ref() == Some(&object) {
                            browse.list_selection = None;
                        }
                        if kind == DefinitionKind::View
                            && let Some(tab) =
                                browse.tables.iter().position(|t| t.object == target.table)
                        {
                            browse.remove_table_tab(tab);
                        }
                        wb.status = format!("{label}成功");
                        wb.status_error = false;
                        wb.load_database_catalog(target.connection.clone(), Some(folder), w, cx);
                    }
                    other => {
                        let message = match other {
                            Err(error) => format!("{error:#}"),
                            _ => "数据库返回了不匹配的结果，请刷新核对".into(),
                        };
                        wb.status = format!("{label}失败 · {message}");
                        wb.status_error = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
