use super::*;
use crate::ui::dialogs;
use devkit::database::catalog::transfer::{Format, Transfer};
use gpui_kit::component::WindowExt;
mod wizard;
use wizard::TransferFormat;
pub(super) use wizard::{TransferWizard, wizard_finished};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Import,
    Export,
}

impl Direction {
    fn title(self) -> &'static str {
        match self {
            Self::Import => "导入表数据",
            Self::Export => "导出表数据",
        }
    }
}

impl TableTarget {
    pub(super) fn sql_view_export_item(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        connection: &DatabaseConnection,
    ) -> PopupMenu {
        let target = self.clone();
        menu.item(
            tree_menu_item(
                view,
                "导出数据…",
                assets::IconName::Download,
                move |wb, w, cx| {
                    wb.database_actions().choose_transfer_format(
                        target.clone(),
                        Direction::Export,
                        w,
                        cx,
                    )
                },
            )
            .disabled(!self.can_change(connection)),
        )
    }

    pub(super) fn dump_menu(
        &self,
        view: &WeakEntity<Workbench>,
        menu: PopupMenu,
        enabled: bool,
        tables_only: bool,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let view = view.clone();
        let target = self.clone();
        menu.submenu("转储 SQL 文件", window, cx, move |mut menu, _, _| {
            let labels = if tables_only {
                ["表结构和数据…", "仅表结构…"]
            } else {
                ["结构和数据…", "仅结构…"]
            };
            for (label, data) in labels.into_iter().zip([true, false]) {
                let target = target.clone();
                menu = menu.item(
                    tree_menu_item(
                        &view,
                        label,
                        assets::IconName::Download,
                        move |wb, w, cx| {
                            wb.database_actions()
                                .export_sql(target.clone(), data, w, cx)
                        },
                    )
                    .disabled(!enabled),
                );
            }
            menu
        })
    }

    pub(super) fn transfer_menu(
        &self,
        view: &WeakEntity<Workbench>,
        connection: &DatabaseConnection,
        menu: PopupMenu,
    ) -> PopupMenu {
        let mut menu = menu.separator();
        for (direction, label, icon) in [
            (Direction::Import, "导入数据…", assets::IconName::Upload),
            (Direction::Export, "导出数据…", assets::IconName::Download),
        ] {
            let target = self.clone();
            menu = menu.item(
                tree_menu_item(view, label, icon, move |this, window, cx| {
                    this.database_actions().choose_transfer_format(
                        target.clone(),
                        direction,
                        window,
                        cx,
                    );
                })
                .disabled(if direction == Direction::Import {
                    !self.can_change(connection)
                } else {
                    !self.can_change(connection)
                }),
            );
        }
        menu
    }

    fn transfer_connection<'a>(
        &self,
        database: &'a DatabaseState,
        direction: Direction,
    ) -> anyhow::Result<&'a DatabaseConnection> {
        let connection = self
            .connection(database)
            .context("连接已关闭或重新打开，请重新选择表")?;
        let table = Object::Table(self.table.clone());
        let nodes = &connection.browse.nodes;
        let kind = connection.profile.config.kind();
        let export_view = matches!(direction, Direction::Export)
            && match kind {
                DriverKind::Mysql => Node::find(
                    nodes,
                    &Object::CatalogItem {
                        database: self.table.database.clone(),
                        section: Section::Views,
                        procedure: false,
                        name: self.table.name.clone(),
                    },
                )
                .is_some(),
                DriverKind::Postgres | DriverKind::Oracle | DriverKind::Dameng => {
                    [Section::Views, Section::MaterializedViews]
                        .into_iter()
                        .any(|section| {
                            Node::find(
                                nodes,
                                &Object::PgRelation {
                                    table: self.table.clone(),
                                    section,
                                },
                            )
                            .is_some()
                        })
                }
                DriverKind::Sqlite => Node::find(
                    nodes,
                    &Object::CatalogItem {
                        database: self.table.database.clone(),
                        name: self.table.name.clone(),
                        section: Section::Views,
                        procedure: false,
                    },
                )
                .is_some(),
                _ => false,
            };
        anyhow::ensure!(
            matches!(
                kind,
                DriverKind::Mysql
                    | DriverKind::Postgres
                    | DriverKind::Oracle
                    | DriverKind::Dameng
                    | DriverKind::Sqlite
            ) && (Node::find(nodes, &table).is_some() || export_view),
            "请刷新并重新选择目标对象"
        );
        anyhow::ensure!(
            if direction == Direction::Import {
                self.can_change(connection)
            } else {
                self.can_change(connection)
            },
            "请等待当前操作结束，并先提交或撤销表的暂存改动"
        );
        Ok(connection)
    }
}

impl DatabaseView<'_> {
    pub(super) fn database_table_transfer_buttons(
        &self,
        connection: &DatabaseConnection,
        table: &TablePage,
        cx: &mut Context<Workbench>,
    ) -> impl IntoElement {
        let target = TableTarget::new(connection, &table.object);
        let kind = connection.profile.config.kind();
        let sql_transfer = matches!(
            kind,
            DriverKind::Mysql
                | DriverKind::Postgres
                | DriverKind::Oracle
                | DriverKind::Dameng
                | DriverKind::Sqlite
        );
        let mongo = kind == DriverKind::Mongodb;
        let busy = !connection.main.connected
            || table.busy
            || table.data_pending()
            || connection.browse.changing_object(&table.object);
        let import_enabled = !busy
            && target.can_change(connection)
            && ((sql_transfer
                && !table.sql_view
                && !(kind == DriverKind::Dameng && table.object.database == "SYS")
                && (kind != DriverKind::Sqlite
                    || table
                        .draft
                        .as_ref()
                        .is_some_and(|draft| draft.metadata.read_only_reason.is_none())))
                || (mongo && connection.mongo_collection_can_change(&table.object)));
        let export_enabled = !busy
            && (sql_transfer || mongo || !table.grid.read(cx).delegate().data.columns.is_empty())
            && target.can_change(connection);
        let import = target.clone();
        let grid = table.grid.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                Button::new("database-table-import")
                    .small()
                    .ghost()
                    .label(tr("导入…"))
                    .icon(action_icon(assets::IconName::Upload, import_enabled).size(px(14.)))
                    .disabled(!import_enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if mongo {
                            this.database_actions().choose_mongo_format(
                                import.clone(),
                                true,
                                window,
                                cx,
                            );
                        } else {
                            this.database_actions().choose_transfer_format(
                                import.clone(),
                                Direction::Import,
                                window,
                                cx,
                            );
                        }
                    })),
            )
            .child(
                Button::new("database-table-export")
                    .small()
                    .ghost()
                    .label(if sql_transfer || mongo {
                        "导出…"
                    } else {
                        "导出本页…"
                    })
                    .icon(action_icon(assets::IconName::Download, export_enabled).size(px(14.)))
                    .disabled(!export_enabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let data = grid.read(cx).delegate().visible_data(cx);
                        this.database_actions().open_transfer_wizard(
                            target.clone(),
                            Direction::Export,
                            kind,
                            (!data.columns.is_empty()).then_some(data),
                            window,
                            cx,
                        );
                    })),
            )
    }
}

impl DatabaseActions<'_> {
    pub(super) fn export_sql_view(
        &mut self,
        target: TableTarget,
        w: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        self.choose_transfer_format(target, Direction::Export, w, cx);
    }

    fn export_sql(
        &mut self,
        target: TableTarget,
        data: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        let Some(connection) = target.connection(self.database) else {
            return;
        };
        let kind = connection.profile.config.kind();
        let source_name = if target.table.name.is_empty() {
            &target.table.database
        } else {
            &target.table.name
        };
        let name: String = source_name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let prompt = dialogs::save_file(&format!("{name}.sql"), cx);
        cx.spawn_in(window, async move |view, cx| {
            let path = prompt.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let result = match path {
                    Ok(Some(path)) => this.database_actions().run_transfer_request(
                        target.clone(),
                        if matches!(
                            kind,
                            DriverKind::Postgres | DriverKind::Oracle | DriverKind::Dameng
                        ) {
                            BrowseRequest::PgDump {
                                table: target.table,
                                path,
                                data,
                            }
                        } else if kind == DriverKind::Sqlite {
                            BrowseRequest::SqliteDump {
                                table: (!target.table.name.is_empty())
                                    .then(|| target.table.name.clone()),
                                path,
                                data,
                            }
                        } else {
                            BrowseRequest::Mysql(if target.table.name.is_empty() {
                                MysqlRequest::DumpDatabaseTables {
                                    database: target.table.database,
                                    path,
                                    data,
                                }
                            } else {
                                MysqlRequest::Dump {
                                    table: target.table,
                                    path,
                                    data,
                                }
                            })
                        },
                        Direction::Export,
                        None,
                        window,
                        cx,
                    ),
                    Ok(None) => return,
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    this.database_actions()
                        .transfer_error(Direction::Export, &error, cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn choose_transfer_format(
        &mut self,
        target: TableTarget,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        match target.transfer_connection(self.database, direction) {
            Ok(connection) => self.open_transfer_wizard(
                target,
                direction,
                connection.profile.config.kind(),
                None,
                window,
                cx,
            ),
            Err(error) => self.transfer_error(direction, &error, cx),
        }
    }

    pub(super) fn choose_mongo_format(
        &mut self,
        target: TableTarget,
        import: bool,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) {
        if target.connection(self.database).is_some_and(|connection| {
            target.can_change(connection)
                && (!import || connection.mongo_collection_can_change(&target.table))
        }) {
            self.open_transfer_wizard(
                target,
                if import {
                    Direction::Import
                } else {
                    Direction::Export
                },
                DriverKind::Mongodb,
                None,
                window,
                cx,
            );
        }
    }

    fn start_wizard_transfer(
        &mut self,
        target: TableTarget,
        direction: Direction,
        format: TransferFormat,
        path: PathBuf,
        wizard: WeakEntity<TransferWizard>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> anyhow::Result<()> {
        let format = match format {
            TransferFormat::Sql(format) => format,
            TransferFormat::Mongo(format) => {
                return self.run_mongo_transfer(
                    target,
                    direction == Direction::Import,
                    path,
                    format,
                    wizard,
                    window,
                    cx,
                );
            }
        };
        let connection = target.transfer_connection(self.database, direction)?;
        let transfer = match direction {
            Direction::Import => Transfer::Import { path, format },
            Direction::Export => Transfer::Export { path, format },
        };
        let table = target.table.clone();
        let request = match connection.profile.config.kind() {
            DriverKind::Mysql => BrowseRequest::MysqlTransfer { table, transfer },
            DriverKind::Postgres | DriverKind::Oracle | DriverKind::Dameng => {
                BrowseRequest::PgTransfer { table, transfer }
            }
            DriverKind::Sqlite => BrowseRequest::SqliteTransfer { table, transfer },
            _ => anyhow::bail!("此连接不支持整表传输"),
        };
        self.run_transfer_request(target, request, direction, Some(wizard), window, cx)
    }

    fn run_transfer_request(
        &mut self,
        target: TableTarget,
        request: BrowseRequest,
        direction: Direction,
        wizard: Option<WeakEntity<TransferWizard>>,
        window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> anyhow::Result<()> {
        let connection = if matches!(
            &request,
            BrowseRequest::Mysql(
                MysqlRequest::DumpDatabaseTables { .. } | MysqlRequest::Dump { .. }
            ) | BrowseRequest::SqliteDump { .. }
                | BrowseRequest::PgDump { .. }
        ) {
            target
                .connection(self.database)
                .filter(|c| {
                    c.catalog_scope_ready(Some(&target.table.database))
                        && (target.table.name.is_empty()
                            || Node::find(&c.browse.nodes, &Object::Table(target.table.clone()))
                                .is_some())
                })
                .context("请重新打开目标库后再转储")?
        } else {
            target.transfer_connection(self.database, direction)?
        };
        let response = connection
            .browse
            .session
            .as_ref()
            .context("浏览会话已关闭")?
            .load(request)?;
        let index = self.database.connection_index(&target.connection).unwrap();
        let browse = &mut self.database.connections[index].browse;
        browse.changing_table = Some(target.table.clone());
        if let Some(table) = browse
            .tables
            .iter_mut()
            .find(|table| table.object == target.table)
        {
            table.busy = true;
        }
        self.status.message = format!("正在{}…", direction.title());
        self.status.error = false;
        cx.spawn_in(window, async move |view, cx| {
            let reply = response
                .await
                .context(match direction {
                    Direction::Import => "导入结果未确认，请刷新表核对后再操作",
                    Direction::Export => "导出会话意外结束",
                })
                .and_then(|reply| reply);
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(index) = this
                    .database
                    .connection_index(&target.connection)
                    .filter(|&i| this.database.connections[i].generation == target.generation)
                else {
                    return;
                };
                let browse = &mut this.database.connections[index].browse;
                browse.changing_table = None;
                if let Some(table) = browse
                    .tables
                    .iter_mut()
                    .find(|table| table.object == target.table)
                {
                    table.busy = false;
                }
                match reply {
                    Ok(
                        BrowseReply::MysqlImported(count)
                        | BrowseReply::PgImported(count)
                        | BrowseReply::SqliteImported(count),
                    ) => {
                        this.status.message = format!("已导入 {count} 行");
                        this.status.error = false;
                        this.database_actions().load_database_table(
                            target.connection,
                            target.table,
                            TableMode::Data,
                            0,
                            window,
                            cx,
                        );
                    }
                    Ok(
                        BrowseReply::MysqlExported
                        | BrowseReply::PgExported
                        | BrowseReply::SqliteExported,
                    ) => {
                        this.status.message = "表数据已导出".into();
                        this.status.error = false;
                    }
                    Err(error) => this
                        .database_actions()
                        .transfer_error(direction, &error, cx),
                    _ => this.database_actions().transfer_error(
                        direction,
                        &anyhow::anyhow!("数据库返回了不匹配的结果"),
                        cx,
                    ),
                }
                wizard_finished(wizard.as_ref(), this.status.error, &this.status.message, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn transfer_error(
        &mut self,
        direction: Direction,
        error: &anyhow::Error,
        cx: &mut Context<Workbench>,
    ) {
        self.status.message = format!("{}失败 · {error}", direction.title());
        self.status.error = true;
        cx.notify();
    }
}
